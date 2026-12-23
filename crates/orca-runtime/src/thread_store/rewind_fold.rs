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
//! - One that cannot be applied, with counts past the end of the list or a
//!   kind this version does not know, is skipped with a warning: the
//!   conversation loads as it was before that record, with what came after
//!   it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use orca_core::conversation::{Message, NestedInstructionVersion, RepeatToolStreak};

use super::types::SessionRewindRecord;
use crate::history::{CompactionRecord, ContextSummaryRecord};

/// A message as the fold sees it.
pub(super) trait FoldedMessage: Sized {
    fn is_user(&self) -> bool;
    fn is_system(&self) -> bool;
    /// The message a rewind's summary is folded in as. `replaced` are the
    /// messages it stands for.
    fn rewind_summary(summary: &str, pinned: bool, replaced: Vec<Self>) -> Self;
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
}

/// The folded conversation at one point of the fold.
#[derive(Clone, Debug)]
pub(super) struct FoldedConversation<T = Message> {
    pub(super) messages: Vec<T>,
    /// The saved id of each message, where it has one.
    pub(super) anchors: Vec<Option<String>>,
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

/// The conversation fold: the list as it stands, and the list as it stood
/// before each compaction snapshot still in effect, for a rewind to a
/// message from before it.
#[derive(Debug)]
pub(super) struct ConversationFold<T = Message> {
    pub(super) current: FoldedConversation<T>,
    before_compactions: Vec<FoldedConversation<T>>,
    /// What was done with each rewind record that could not be applied.
    pub(super) warnings: Vec<String>,
    /// Whether to keep the messages a truncate record removes, in
    /// `removed`, for history search.
    pub(super) keep_removed: bool,
    pub(super) removed: Vec<T>,
}

impl<T> Default for ConversationFold<T> {
    fn default() -> Self {
        Self {
            current: FoldedConversation::default(),
            before_compactions: Vec::new(),
            warnings: Vec::new(),
            keep_removed: false,
            removed: Vec::new(),
        }
    }
}

impl<T: FoldedMessage> ConversationFold<T> {
    /// A compaction snapshot replaces the list with `next`; the list as it
    /// stood is kept for a rewind to one of its messages.
    pub(super) fn compact(&mut self, next: FoldedConversation<T>) {
        let before = std::mem::replace(&mut self.current, next);
        self.before_compactions.push(before);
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

    /// Each message that comes before `place`, with its saved id, in the
    /// order of [`Self::user_messages_with_ids`].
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
            .flat_map(|list| list.messages.iter().zip(&list.anchors))
            .chain(last.messages.iter().zip(&last.anchors).take(position))
            .map(|(message, anchor)| (anchor.as_deref(), message))
    }

    /// Each user message with a saved id, with its id, in order: those of
    /// the list as it stood before each compaction still in effect, then
    /// those of the list as it stands.
    pub(super) fn user_messages_with_ids(&self) -> impl Iterator<Item = (&str, &T)> {
        self.before_compactions
            .iter()
            .chain(std::iter::once(&self.current))
            .flat_map(|list| list.messages.iter().zip(&list.anchors))
            .filter_map(|(message, anchor)| match anchor {
                Some(id) if message.is_user() => Some((id.as_str(), message)),
                _ => None,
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
        let mut lists = self.before_compactions.split_off(snapshot).into_iter();
        if let Some(list) = lists.next() {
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
        let counts = match self.locate(&record.at_message_id) {
            // The message the record names places the cut.
            Some(place) => {
                let (position, after) = self.bring_back(place);
                gone = after;
                self.current.counts_before(position)
            }
            // A record that names no user message cuts by its counts.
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
                // Everything before the message folds into the summary,
                // which replaces the compactions and summaries, and the
                // lists from before a compaction.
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
                }
                self.before_compactions.clear();
            }
        }
        Ok(())
    }
}
