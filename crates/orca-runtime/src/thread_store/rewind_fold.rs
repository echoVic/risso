//! Where a `session.rewind` record cuts a saved conversation.
//!
//! The loader folds a saved conversation into one list of messages: a
//! compaction snapshot (`/compact`, or an automatic compaction) replaces
//! the list with its own, and a rewind cuts it. One rule places every cut,
//! for the loader, for history search and for what writes a rewind
//! (`/rewind`, `Esc`): the cut is made in that list, never in the raw
//! records, and a record's counts are counts of that list. So a load after a
//! rewind gives what the live conversation held.
//!
//! - A record whose `at_message_id` names a user message of the list cuts
//!   at that message; its counts are not needed.
//! - One whose message was in the list as it stood before a compaction
//!   snapshot brings that list back and cuts there, as `/rewind` to a
//!   message from before `/compact` does in a live conversation. This also
//!   opens the files earlier versions saved such a rewind to, with counts
//!   of the list before the snapshot.
//! - One that names no user message, as `Esc` taking back a message a
//!   compaction kept (a snapshot's messages have no ids), cuts by its
//!   counts alone.
//! - A snapshot's messages are copies of the last messages of the list it
//!   replaces, and are matched back to them: `/rewind` lists a copy by the
//!   id its message was saved with, and no longer lists that message as
//!   it stood before the compaction, so a cut that removes the copy removes
//!   the message from the list, from history search and from the view.
//! - One that cannot be applied, with counts past the end of the list or a
//!   kind this version does not know, is skipped with a warning: the
//!   conversation loads as it was before that record, with what came after
//!   it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use orca_core::conversation::{Message, NestedInstructionVersion, RepeatToolStreak};

use super::types::{SessionRewindRecord, StoredMessage};
use crate::history::{CompactionRecord, ContextSummaryRecord};

/// A message as the fold sees it.
pub(super) trait FoldedMessage: Sized + Clone {
    fn is_user(&self) -> bool;
    fn is_system(&self) -> bool;
    /// The message a rewind's summary is folded in as. `replaced` are the
    /// messages it stands for.
    fn rewind_summary(summary: &str, pinned: bool, replaced: Vec<Self>) -> Self;
    /// Whether `copy`, a message of a compaction snapshot, is this message
    /// as the compaction kept it.
    fn copied_as(&self, copy: &Self) -> bool;
    /// Gives `copy`, the compaction's copy of this message, what the fold
    /// knows of this message.
    fn keep_copy(&self, copy: &mut Self);
    /// What a compaction's summary keeps of this message when it replaces
    /// it, if the fold tracks what summaries stand for.
    fn summarized(&self) -> Option<Self>;
}

impl FoldedMessage for Message {
    fn is_user(&self) -> bool {
        matches!(self, Message::User { .. })
    }

    fn is_system(&self) -> bool {
        matches!(self, Message::System { .. })
    }

    fn rewind_summary(summary: &str, pinned: bool, _replaced: Vec<Self>) -> Self {
        if pinned {
            Message::pinned_system(summary.to_owned())
        } else {
            Message::system(summary.to_owned())
        }
    }

    fn copied_as(&self, copy: &Self) -> bool {
        message_key(self) == message_key(copy)
    }

    /// The copy is what the conversation holds.
    fn keep_copy(&self, _copy: &mut Self) {}

    fn summarized(&self) -> Option<Self> {
        None
    }
}

/// What tells a message a compaction kept from the others: its role and
/// text, a reply's calls, and a tool's result by its call, as a compaction
/// may shorten a result and leave out images and reasoning.
pub(super) fn message_key(message: &Message) -> u64 {
    match message {
        Message::System {
            content, pinned, ..
        } => key_of(("system", content, pinned)),
        Message::User { content, .. } => key_of(("user", content)),
        Message::Assistant {
            content,
            tool_calls,
            ..
        } => key_of((
            "assistant",
            content,
            tool_calls
                .iter()
                .map(|call| (&call.id, &call.function_name))
                .collect::<Vec<_>>(),
        )),
        Message::Tool { tool_call_id, .. } => key_of(("tool", tool_call_id)),
    }
}

/// [`message_key`] of a message as saved.
pub(super) fn stored_message_key(message: &StoredMessage) -> u64 {
    match message {
        StoredMessage::System {
            content, pinned, ..
        } => key_of(("system", content, pinned)),
        StoredMessage::User { content, .. } => key_of(("user", content)),
        StoredMessage::Assistant {
            content,
            tool_calls,
            ..
        } => key_of((
            "assistant",
            content,
            tool_calls
                .iter()
                .map(|call| (&call.id, &call.function_name))
                .collect::<Vec<_>>(),
        )),
        StoredMessage::Tool { tool_call_id, .. } => key_of(("tool", tool_call_id)),
    }
}

fn key_of(parts: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

/// Whether `record`, after `messages` messages and no compaction or other
/// summary (`structure`), is the summary a conversation inherits when it
/// starts from the messages of another, as a fork does: it stands before
/// those messages, so a cut among them keeps it. A fork writes it before
/// the messages it copies; earlier versions wrote it after them, with both
/// counts the number of messages copied. A rolling summary is never like
/// that: it follows the compaction it summarizes, with the same counts.
pub(super) fn inherited_summary(
    record: &ContextSummaryRecord,
    messages: usize,
    structure: bool,
) -> bool {
    !structure
        && record.before_messages == record.after_messages
        && record.after_messages == messages
}

/// The folded conversation at one point of the fold.
#[derive(Clone, Debug)]
pub(super) struct FoldedConversation<T = Message> {
    pub(super) messages: Vec<T>,
    /// The saved id of each message, where it has one.
    pub(super) anchors: Vec<Option<String>>,
    /// For a compaction's copy of a message, the id that message was saved
    /// with, which `/rewind` lists the copy by.
    pub(super) copy_of: Vec<Option<String>>,
    /// Whether a later compaction kept a copy of each message: `/rewind`
    /// lists the copy instead.
    copied: Vec<bool>,
    pub(super) compactions: Vec<CompactionRecord>,
    /// How many messages the list held when each compaction was recorded.
    compactions_at: Vec<usize>,
    pub(super) summaries: Vec<ContextSummaryRecord>,
    /// How many messages the list held when each summary was recorded.
    summaries_at: Vec<usize>,
    /// The messages each summary stands for, where the fold is told.
    summaries_stand_for: Vec<Vec<T>>,
    pub(super) repeat_tool_streak: Option<RepeatToolStreak>,
    pub(super) nested_instructions: BTreeMap<PathBuf, NestedInstructionVersion>,
    pub(super) written_instruction_sources: Vec<PathBuf>,
}

impl<T> Default for FoldedConversation<T> {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            anchors: Vec::new(),
            copy_of: Vec::new(),
            copied: Vec::new(),
            compactions: Vec::new(),
            compactions_at: Vec::new(),
            summaries: Vec::new(),
            summaries_at: Vec::new(),
            summaries_stand_for: Vec::new(),
            repeat_tool_streak: None,
            nested_instructions: BTreeMap::new(),
            written_instruction_sources: Vec::new(),
        }
    }
}

impl<T: FoldedMessage> FoldedConversation<T> {
    pub(super) fn push_message(&mut self, message: T, anchor: Option<String>) {
        self.messages.push(message);
        self.anchors.push(anchor);
        self.copy_of.push(None);
        self.copied.push(false);
    }

    /// The id `/rewind` lists the message at `position` by, if it lists it.
    fn listed_id(&self, position: usize) -> Option<&str> {
        if self.copied[position] {
            return None;
        }
        self.anchors[position]
            .as_deref()
            .or(self.copy_of[position].as_deref())
    }

    pub(super) fn push_compaction(&mut self, record: CompactionRecord) {
        self.compactions.push(record);
        self.compactions_at.push(self.messages.len());
    }

    pub(super) fn push_summary(&mut self, record: ContextSummaryRecord) {
        self.summaries.push(record);
        self.summaries_at.push(self.messages.len());
        self.summaries_stand_for.push(Vec::new());
    }

    /// A summary that stands for what came before every message of the
    /// list, as a compaction snapshot's does: a cut among them keeps it.
    /// `stands_for` are the messages it replaced.
    pub(super) fn push_summary_before_messages(
        &mut self,
        record: ContextSummaryRecord,
        stands_for: Vec<T>,
    ) {
        self.summaries.push(record);
        self.summaries_at.push(0);
        self.summaries_stand_for.push(stands_for);
    }

    /// The messages of the list, and those its summaries stand for, which
    /// go with it.
    pub(super) fn into_messages(self) -> impl Iterator<Item = T> {
        self.messages
            .into_iter()
            .chain(self.summaries_stand_for.into_iter().flatten())
    }

    /// What the summaries of the list stand for.
    pub(super) fn summaries_stand_for(&self) -> impl Iterator<Item = &T> {
        self.summaries_stand_for.iter().flatten()
    }

    /// The counts a cut before `position` keeps: the compactions and
    /// summaries recorded before the message there.
    fn counts_before(&self, position: usize) -> RewindCounts {
        RewindCounts {
            messages: position,
            compactions: self
                .compactions_at
                .iter()
                .take_while(|at| **at <= position)
                .count(),
            summaries: self
                .summaries_at
                .iter()
                .take_while(|at| **at <= position)
                .count(),
        }
    }

    /// Keeps what `counts` count and returns the messages it removes, then
    /// what the summaries it removes stood for.
    fn truncate(&mut self, counts: RewindCounts) -> (Vec<T>, Vec<T>) {
        let removed = self.messages.split_off(counts.messages);
        self.anchors.truncate(counts.messages);
        self.copy_of.truncate(counts.messages);
        self.copied.truncate(counts.messages);
        self.compactions.truncate(counts.compactions);
        self.compactions_at.truncate(counts.compactions);
        self.summaries.truncate(counts.summaries);
        self.summaries_at.truncate(counts.summaries);
        let stood_for = self
            .summaries_stand_for
            .drain(counts.summaries.min(self.summaries_stand_for.len())..)
            .flatten()
            .collect();
        (removed, stood_for)
    }

    /// Where the user message saved as `message_id` stands in the list.
    fn position_of(&self, message_id: &str) -> Option<usize> {
        self.messages
            .iter()
            .zip(&self.anchors)
            .position(|(message, anchor)| {
                message.is_user() && anchor.as_deref() == Some(message_id)
            })
    }
}

/// The counts of a cut: how many messages, compactions and summaries of the
/// folded list it keeps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct RewindCounts {
    pub(crate) messages: usize,
    pub(crate) compactions: usize,
    pub(crate) summaries: usize,
}

/// A user message `/rewind` lists: see
/// [`ConversationFold::user_messages_listed`].
pub(super) struct ListedMessage<'a, T> {
    pub(super) message_id: &'a str,
    pub(super) message: &'a T,
    pub(super) before_compaction: bool,
}

/// Where a cut goes in the folded conversation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CutPlace {
    /// At this position of the conversation as it stands.
    Here(usize),
    /// At `position` of the conversation as it stood before the compaction
    /// snapshot numbered `snapshot` among those still in effect, which
    /// comes back.
    BeforeCompaction { snapshot: usize, position: usize },
}

/// Which cut a rewind record makes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RewindKind {
    Truncate,
    SummarizeFrom,
    SummarizeUpTo,
}

/// Where a record cuts the list as it stands, when the message it names is
/// at `position`. After an earlier rewind, v0.6.5 could place a summary
/// before the message it saved: its count of the messages it kept, or
/// dropped from the front, says where it cut. This version saves the two
/// the same.
fn cut_position(kind: RewindKind, record: &SessionRewindRecord, position: usize) -> usize {
    let count = |value: u32| usize::try_from(value).unwrap_or(usize::MAX);
    match kind {
        RewindKind::Truncate => position,
        RewindKind::SummarizeFrom => position.min(count(record.kept_messages)),
        RewindKind::SummarizeUpTo => position.min(count(record.dropped_messages)),
    }
}

/// The conversation fold: the list as it stands, and the list as it stood
/// before each compaction snapshot still in effect, for a rewind to a
/// message from before it.
#[derive(Debug)]
pub(super) struct ConversationFold<T = Message> {
    pub(super) current: FoldedConversation<T>,
    before_compactions: Vec<FoldedConversation<T>>,
    /// The lists from before compactions the fold no longer has, as they
    /// stood, each set with the lists from before its own compactions: a
    /// summary up to a message drops them, and a cut that brings one back
    /// changes it. They are kept only to place a rewind record that names
    /// one of their messages, as v0.6.5 listed them for good.
    retired: Vec<Vec<FoldedConversation<T>>>,
    /// What was done with each rewind record that could not be applied.
    pub(super) warnings: Vec<String>,
    /// Whether to keep the messages a truncate record removes, in
    /// `removed`, for history search, and the ones a record brings back
    /// from a retired list, in `restored`.
    pub(super) keep_removed: bool,
    pub(super) removed: Vec<T>,
    pub(super) restored: Vec<T>,
}

impl<T> Default for ConversationFold<T> {
    fn default() -> Self {
        Self {
            current: FoldedConversation::default(),
            before_compactions: Vec::new(),
            retired: Vec::new(),
            warnings: Vec::new(),
            keep_removed: false,
            removed: Vec::new(),
            restored: Vec::new(),
        }
    }
}

impl<T: FoldedMessage> ConversationFold<T> {
    /// A compaction snapshot replaces the list with `next`; the list as it
    /// stood is kept for a rewind to one of its messages. The snapshot's
    /// messages are copies, without ids, of messages of the list: each is
    /// matched to the one it copies, from the end, as a compaction keeps the
    /// last messages. `summary`, the snapshot's, stands for the messages it
    /// did not keep and for what the list's summaries stood for.
    pub(super) fn compact(
        &mut self,
        mut next: FoldedConversation<T>,
        summary: Option<ContextSummaryRecord>,
    ) {
        let before = &mut self.current;
        let mut end = before.messages.len();
        for index in (0..next.messages.len()).rev() {
            let Some(at) = before.messages[..end]
                .iter()
                .rposition(|said| said.copied_as(&next.messages[index]))
            else {
                continue;
            };
            end = at;
            before.messages[at].keep_copy(&mut next.messages[index]);
            next.copy_of[index] = before.anchors[at]
                .clone()
                .or_else(|| before.copy_of[at].clone());
            before.copied[at] = true;
        }
        if let Some(record) = summary {
            let stands_for = before
                .messages
                .iter()
                .zip(&before.copied)
                .filter(|(_, copied)| !**copied)
                .map(|(message, _)| message)
                .chain(before.summaries_stand_for())
                .filter_map(T::summarized)
                .collect();
            next.push_summary_before_messages(record, stands_for);
        }
        let before = std::mem::replace(&mut self.current, next);
        self.before_compactions.push(before);
    }

    /// A summary record, placed as [`inherited_summary`] says.
    pub(super) fn push_summary_record(&mut self, record: ContextSummaryRecord) {
        let list = &mut self.current;
        let structure = !list.compactions.is_empty()
            || !list.summaries.is_empty()
            || !self.before_compactions.is_empty();
        if inherited_summary(&record, list.messages.len(), structure) {
            list.push_summary_before_messages(record, Vec::new());
        } else {
            list.push_summary(record);
        }
    }

    /// Where a cut at the user message saved as `message_id` goes: in the
    /// list as it stands, or as it stood before a compaction.
    pub(super) fn locate(&self, message_id: &str) -> Option<CutPlace> {
        if message_id.is_empty() {
            return None;
        }
        if let Some(position) = self.current.position_of(message_id) {
            return Some(CutPlace::Here(position));
        }
        self.before_compactions
            .iter()
            .enumerate()
            .rev()
            .find_map(|(snapshot, list)| {
                list.position_of(message_id)
                    .map(|position| CutPlace::BeforeCompaction { snapshot, position })
            })
    }

    /// As [`Self::locate`], and also any other message of the list as it
    /// stands. A record naming a message that is not a user message cuts
    /// by its counts, which are those of the list as it stands.
    pub(super) fn locate_any(&self, message_id: &str) -> Option<CutPlace> {
        self.locate(message_id).or_else(|| {
            self.current
                .anchors
                .iter()
                .position(|anchor| anchor.as_deref() == Some(message_id))
                .map(CutPlace::Here)
        })
    }

    /// Where a message with the id stands in the first list from before a
    /// compaction still in effect that holds it.
    pub(super) fn locate_before_compactions(&self, message_id: &str) -> Option<CutPlace> {
        self.before_compactions
            .iter()
            .enumerate()
            .find_map(|(snapshot, list)| {
                list.anchors
                    .iter()
                    .position(|anchor| anchor.as_deref() == Some(message_id))
                    .map(|position| CutPlace::BeforeCompaction { snapshot, position })
            })
    }

    /// The message a cut at `place` cuts before.
    pub(super) fn message_at(&self, place: CutPlace) -> Option<&T> {
        match place {
            CutPlace::Here(position) => self.current.messages.get(position),
            CutPlace::BeforeCompaction { snapshot, position } => self
                .before_compactions
                .get(snapshot)?
                .messages
                .get(position),
        }
    }

    /// Each message that comes before `place`, with the id `/rewind` lists
    /// it by, in the order of [`Self::user_messages_with_ids`].
    pub(super) fn messages_before(
        &self,
        place: CutPlace,
    ) -> impl Iterator<Item = (Option<&str>, &T)> {
        let (lists, last, position) = match place {
            CutPlace::Here(position) => (&self.before_compactions[..], &self.current, position),
            CutPlace::BeforeCompaction { snapshot, position } => (
                &self.before_compactions[..snapshot],
                &self.before_compactions[snapshot],
                position,
            ),
        };
        lists
            .iter()
            .flat_map(|list| (0..list.messages.len()).map(move |at| (list, at)))
            .chain((0..position.min(last.messages.len())).map(move |at| (last, at)))
            .map(|(list, at)| (list.listed_id(at), &list.messages[at]))
    }

    /// Each user message `/rewind` lists, with the id it lists it by, in
    /// order: those of the list as it stood before each compaction still in
    /// effect, then those of the list as it stands. A message a compaction
    /// kept is listed once, as the copy, by the id it was saved with.
    pub(super) fn user_messages_with_ids(&self) -> impl Iterator<Item = (&str, &T)> {
        self.user_messages_listed()
            .map(|listed| (listed.message_id, listed.message))
    }

    /// As [`Self::user_messages_with_ids`], with whether each is from
    /// before a compaction still in effect: one of a list from before it,
    /// or a copy it kept. A cut at such a message brings back the list
    /// from before that compaction.
    pub(super) fn user_messages_listed(&self) -> impl Iterator<Item = ListedMessage<'_, T>> {
        let lists = self.before_compactions.len();
        self.before_compactions
            .iter()
            .chain(std::iter::once(&self.current))
            .enumerate()
            .flat_map(move |(index, list)| {
                (0..list.messages.len()).map(move |at| (index < lists, list, at))
            })
            .filter_map(|(before, list, at)| {
                let message = &list.messages[at];
                match list.listed_id(at) {
                    Some(message_id) if message.is_user() => Some(ListedMessage {
                        message_id,
                        message,
                        before_compaction: before || list.anchors[at].is_none(),
                    }),
                    _ => None,
                }
            })
    }

    /// Brings back the list as it stood before `place`'s compaction, if it
    /// is in one, and returns the position in the list as it stands now,
    /// with the messages of the lists after it, which go.
    fn bring_back(&mut self, place: CutPlace) -> (usize, Vec<T>) {
        let (snapshot, position) = match place {
            CutPlace::Here(position) => return (position, Vec::new()),
            CutPlace::BeforeCompaction { snapshot, position } => (snapshot, position),
        };
        let mut gone = Vec::new();
        // The lists as they stood, for a later record that names one of
        // their messages.
        let mut stood = self.before_compactions.clone();
        stood.push(self.current.clone());
        self.retired.push(stood);
        let mut lists = self.before_compactions.split_off(snapshot).into_iter();
        if let Some(mut list) = lists.next() {
            // The copies of its messages go with the lists after it.
            list.copied.fill(false);
            let after = std::mem::replace(&mut self.current, list);
            for list in lists.chain(std::iter::once(after)) {
                gone.extend(list.into_messages());
            }
        }
        (position, gone)
    }

    /// Cuts the conversation before `place`, as a truncate record does,
    /// and returns the counts the record keeps.
    pub(super) fn cut(&mut self, place: CutPlace) -> RewindCounts {
        let (position, _) = self.bring_back(place);
        let counts = self.current.counts_before(position);
        self.current.truncate(counts);
        counts
    }

    /// Takes the messages from `place` on out of the conversation, which
    /// keeps the compactions and summaries recorded before it, and returns
    /// them with the counts kept.
    pub(super) fn split_off(&mut self, place: CutPlace) -> (Vec<T>, RewindCounts) {
        let (position, _) = self.bring_back(place);
        let counts = self.current.counts_before(position);
        let (after, _) = self.current.truncate(counts);
        (after, counts)
    }

    /// Where a retired list holds the user message saved as `message_id`:
    /// the set, the list in it and the position, the latest first.
    fn locate_retired(&self, message_id: &str) -> Option<(usize, usize, usize)> {
        self.retired
            .iter()
            .enumerate()
            .rev()
            .find_map(|(set, lists)| {
                lists
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(list, conversation)| {
                        conversation
                            .position_of(message_id)
                            .map(|position| (set, list, position))
                    })
            })
    }

    /// Brings back the conversation as it was when the message at
    /// `position` of a retired list was sent: that list, with the lists
    /// from before its compactions, as v0.6.5 did live. Returns the
    /// messages of the conversation it replaces, which go.
    fn bring_back_retired(&mut self, set: usize, list: usize, position: usize) -> Vec<T> {
        let lists = &self.retired[set];
        let current = lists[list].clone();
        let before = lists[..list].to_vec();
        if self.keep_removed {
            self.restored.extend(
                before
                    .iter()
                    .flat_map(|list| list.messages.iter())
                    .chain(&current.messages[..position])
                    .cloned(),
            );
        }
        let mut replaced = std::mem::replace(&mut self.before_compactions, before);
        let after = std::mem::replace(&mut self.current, current);
        // The copies of its messages go with the lists after it.
        self.current.copied.fill(false);
        let gone = after.clone().into_messages().collect();
        replaced.push(after);
        self.retired.push(replaced);
        gone
    }

    /// Applies a rewind record. One that cannot be applied is skipped, and
    /// a warning says so.
    pub(super) fn apply_rewind(&mut self, record: &SessionRewindRecord) {
        if let Err(why) = self.try_apply_rewind(record) {
            self.warnings.push(format!(
                "a rewind saved in this conversation could not be applied ({why}), so it was \
                 skipped: the conversation is loaded as it was before that rewind, with what \
                 came after it"
            ));
        }
    }

    fn try_apply_rewind(&mut self, record: &SessionRewindRecord) -> Result<(), String> {
        let Some(conversation) = &record.conversation else {
            // A rewind of the files only cuts nothing.
            return Ok(());
        };
        let kind = match conversation.kind.as_str() {
            "truncate" => RewindKind::Truncate,
            "summarize_from" => RewindKind::SummarizeFrom,
            "summarize_up_to" => RewindKind::SummarizeUpTo,
            other => return Err(format!("its kind '{other}' is not known")),
        };
        // The messages the rewind takes out of the conversation.
        let mut gone = Vec::new();
        let id = record.at_message_id.as_str();
        let counts = match self.locate_any(id) {
            // The message the record names places the cut.
            Some(place) => {
                let (position, after) = self.bring_back(place);
                gone = after;
                self.current
                    .counts_before(cut_position(kind, record, position))
            }
            // Or the message of a list from before that the fold no longer
            // has, which v0.6.5 listed.
            None if !id.is_empty() => {
                let (set, list, position) = self
                    .locate_retired(id)
                    .ok_or_else(|| format!("its message {id} is not in the conversation"))?;
                gone = self.bring_back_retired(set, list, position);
                self.current
                    .counts_before(cut_position(kind, record, position))
            }
            // A record that names no message, as Esc after a compaction,
            // cuts by its counts.
            None => {
                let count = |value: u32| usize::try_from(value).unwrap_or(usize::MAX);
                let (name, value) = match kind {
                    RewindKind::SummarizeUpTo => ("dropped_messages", record.dropped_messages),
                    _ => ("kept_messages", record.kept_messages),
                };
                let counts = RewindCounts {
                    messages: count(value),
                    compactions: count(record.kept_compactions),
                    summaries: count(record.kept_summaries),
                };
                let list = &self.current;
                let mut checks = vec![(name, counts.messages, list.messages.len())];
                // A summary up to a message keeps no compaction or summary,
                // whatever its counts say.
                if kind != RewindKind::SummarizeUpTo {
                    checks.push((
                        "kept_compactions",
                        counts.compactions,
                        list.compactions.len(),
                    ));
                    checks.push(("kept_summaries", counts.summaries, list.summaries.len()));
                }
                for (name, value, available) in checks {
                    if value > available {
                        return Err(format!("{name}={value} > {available}"));
                    }
                }
                counts
            }
        };
        let list = &mut self.current;
        match kind {
            RewindKind::Truncate | RewindKind::SummarizeFrom => {
                let (removed, stood_for) = list.truncate(counts);
                gone.extend(removed);
                gone.extend(stood_for);
                // The summary is in the record, so replaying it rewrites no
                // earlier record. A truncate keeps an early record's summary
                // as an unpinned message, which stands for nothing; a
                // summary from a message is pinned, so it stays the
                // conversation's head, and stands for what it replaced.
                if let Some(summary) = &conversation.summary {
                    let pinned = kind == RewindKind::SummarizeFrom;
                    let replaced = if pinned {
                        std::mem::take(&mut gone)
                    } else {
                        Vec::new()
                    };
                    self.current
                        .push_message(T::rewind_summary(summary, pinned, replaced), None);
                }
                if kind == RewindKind::Truncate && self.keep_removed {
                    self.removed.extend(gone);
                }
            }
            RewindKind::SummarizeUpTo => {
                gone.extend(list.messages.drain(..counts.messages));
                list.anchors.drain(..counts.messages);
                list.copy_of.drain(..counts.messages);
                list.copied.drain(..counts.messages);
                // Everything before the message folds into the summary,
                // which replaces the compactions and summaries, and the
                // lists from before a compaction, which are kept to place
                // a later record only.
                list.compactions.clear();
                list.compactions_at.clear();
                list.summaries.clear();
                list.summaries_at.clear();
                gone.extend(list.summaries_stand_for.drain(..).flatten());
                if let Some(summary) = &conversation.summary {
                    // After the saved system prompt, if any, so that it
                    // keeps its place.
                    let at = list
                        .messages
                        .iter()
                        .take_while(|message| message.is_system())
                        .count();
                    list.messages
                        .insert(at, T::rewind_summary(summary, true, gone));
                    list.anchors.insert(at, None);
                    list.copy_of.insert(at, None);
                    list.copied.insert(at, false);
                }
                let retired = std::mem::take(&mut self.before_compactions);
                if !retired.is_empty() {
                    self.retired.push(retired);
                }
            }
        }
        Ok(())
    }
}
