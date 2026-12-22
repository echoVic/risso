//! Streaming reads of saved conversations for `history_search`.
//!
//! Only records that can hold a user prompt, an assistant reply, the session
//! metadata or a conversation cut are parsed. Every other line, tool results
//! above all, is recognized by its first bytes and skipped without parsing its
//! body, so a large tool output costs one pass over its bytes.

use std::fs;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use orca_core::conversation::is_rewindable_user_prompt;

use super::assets::{self, HydrateImages};
use super::local::{collect_session_files, sessions_dir};
use super::types::{SessionMeta, SessionRecord, SessionRewindRecord, StoredMessage};
use super::writer::{
    conversation_record_from_semantic_event, open_history_reader, parse_session_record,
    validate_session_record,
};
use crate::history::SESSION_SCHEMA_VERSION;

/// The first bytes of a line that decide whether it is parsed. Serialized
/// records put their `type` first, and a conversation message its `role`
/// right after two short identifiers, so both fall well inside.
const HEAD_BYTES: usize = 512;
/// A longer prompt or reply is skipped rather than held in memory.
const LINE_MAX_BYTES: usize = 8 * 1024 * 1024;

/// A saved conversation file under the sessions directory (not the archive).
pub(crate) struct SavedConversationFile {
    pub(crate) path: PathBuf,
    pub(crate) modified: SystemTime,
}

/// Saved conversation files, most recently written first.
pub(crate) fn saved_conversation_files() -> io::Result<Vec<SavedConversationFile>> {
    let root = sessions_dir();
    let mut files = Vec::new();
    if !root.is_dir() {
        return Ok(files);
    }
    collect_session_files(&root, &mut |path| {
        if let Ok(metadata) = fs::symlink_metadata(path)
            && metadata.is_file()
        {
            files.push(SavedConversationFile {
                path: path.to_path_buf(),
                modified: metadata.modified().unwrap_or(UNIX_EPOCH),
            });
        }
    })?;
    files.sort_by(|left, right| {
        right
            .modified
            .cmp(&left.modified)
            .then_with(|| right.path.cmp(&left.path))
    });
    Ok(files)
}

/// How many bytes one search may still read, across every file it opens.
pub(crate) struct ReadBudget {
    remaining: u64,
    /// Set when a read stopped before the end of a file for lack of budget.
    pub(crate) exhausted: bool,
}

impl ReadBudget {
    pub(crate) fn new(bytes: u64) -> Self {
        Self {
            remaining: bytes,
            exhausted: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SavedRole {
    User,
    Assistant,
}

/// A user prompt or an assistant reply as saved.
pub(crate) struct SavedMessage<'a> {
    pub(crate) role: SavedRole,
    pub(crate) text: &'a str,
    /// The names of the tools an assistant reply called.
    pub(crate) tools: Vec<&'a str>,
}

enum Line {
    Parse,
    /// A line skipped unparsed; `message` when it holds a conversation message.
    Skipped {
        message: bool,
    },
    End,
}

enum Head {
    Parse,
    Skip { message: bool },
}

/// Reads one saved conversation, newest record last.
pub(crate) struct SavedConversationReader<'b> {
    reader: Box<dyn BufRead>,
    path: PathBuf,
    budget: &'b mut ReadBudget,
    line: Vec<u8>,
}

impl<'b> SavedConversationReader<'b> {
    pub(crate) fn open(path: &Path, budget: &'b mut ReadBudget) -> io::Result<Self> {
        Ok(Self {
            reader: open_history_reader(path)?,
            path: path.to_path_buf(),
            budget,
            line: Vec::new(),
        })
    }

    /// The session metadata when the file starts with readable metadata of a
    /// schema this version reads.
    pub(crate) fn meta(&mut self) -> io::Result<Option<SessionMeta>> {
        loop {
            match self.next_line()? {
                Line::Parse if self.line.iter().all(u8::is_ascii_whitespace) => continue,
                Line::Parse => {
                    return Ok(match self.parse() {
                        Some(SessionRecord::Meta(meta))
                            if meta.schema_version <= SESSION_SCHEMA_VERSION =>
                        {
                            Some(meta)
                        }
                        _ => None,
                    });
                }
                Line::Skipped { .. } | Line::End => return Ok(None),
            }
        }
    }

    /// Offers each user prompt and assistant reply to `visit`, in order, and
    /// returns what it kept, except for messages a later `/rewind` removed
    /// from the conversation. Messages a summary or compaction replaced stay:
    /// they were said, only shortened in the model's context.
    pub(crate) fn messages<T>(
        mut self,
        mut visit: impl FnMut(SavedMessage<'_>) -> Option<T>,
    ) -> io::Result<Vec<T>> {
        let mut kept: Vec<Option<T>> = Vec::new();
        // One slot per message of the folded conversation, in order: whether
        // it is a system message, and the kept result it produced.
        let mut slots: Vec<(bool, Option<usize>)> = Vec::new();
        loop {
            match self.next_line()? {
                Line::End => break,
                Line::Skipped { message } => {
                    if message {
                        slots.push((false, None));
                    }
                }
                Line::Parse => match self.parse() {
                    Some(SessionRecord::Message { message, .. }) => {
                        let system = matches!(message, StoredMessage::System { .. });
                        let result = offer(&message, &mut visit);
                        slots.push((system, keep(&mut kept, result)));
                    }
                    Some(SessionRecord::SemanticEvent { event }) => {
                        if let Ok(Some(record)) = conversation_record_from_semantic_event(&event) {
                            let result = offer(&record.message, &mut visit);
                            slots.push((false, keep(&mut kept, result)));
                        }
                    }
                    Some(SessionRecord::ManualCompactionSnapshot(snapshot)) => {
                        slots = snapshot
                            .messages
                            .iter()
                            .map(|message| (matches!(message, StoredMessage::System { .. }), None))
                            .collect();
                    }
                    Some(SessionRecord::SessionRewind(rewind)) => {
                        apply_rewind(&mut slots, &mut kept, &rewind);
                    }
                    _ => {}
                },
            }
        }
        Ok(kept.into_iter().flatten().collect())
    }

    fn parse(&self) -> Option<SessionRecord> {
        let text = std::str::from_utf8(&self.line)
            .ok()?
            .trim_end_matches(['\r', '\n']);
        match parse_session_record(text) {
            Ok(record) => Some(record),
            Err(_) => {
                let value: serde_json::Value = serde_json::from_str(text).ok()?;
                if !assets::is_asset_record(&value) {
                    return None;
                }
                let value = assets::hydrate(&self.path, value, HydrateImages::None).ok()?;
                validate_session_record(serde_json::from_value(value).ok()?).ok()
            }
        }
    }

    /// Reads the next line into `self.line` unless its head says to skip it.
    /// A line cut short by the read budget is dropped.
    fn next_line(&mut self) -> io::Result<Line> {
        self.line.clear();
        let mut skipping: Option<bool> = None;
        let mut message = false;
        let mut decided = false;
        loop {
            let available = match self.reader.fill_buf() {
                Ok(available) => available,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if available.is_empty() {
                return Ok(match skipping {
                    Some(message) => Line::Skipped { message },
                    None if self.line.is_empty() => Line::End,
                    // An unterminated last line is parsed as it is; a record
                    // still being written fails to parse and is ignored.
                    None => Line::Parse,
                });
            }
            if self.budget.remaining == 0 {
                self.budget.exhausted = true;
                return Ok(Line::End);
            }
            let limit = available
                .len()
                .min(usize::try_from(self.budget.remaining).unwrap_or(usize::MAX));
            let (used, done) = match available[..limit].iter().position(|byte| *byte == b'\n') {
                Some(index) => (index + 1, true),
                None => (limit, false),
            };
            if skipping.is_none() {
                if self.line.len() + used > LINE_MAX_BYTES {
                    skipping = Some(message);
                    self.line.clear();
                } else {
                    self.line.extend_from_slice(&available[..used]);
                }
            }
            self.reader.consume(used);
            self.budget.remaining -= used as u64;
            if skipping.is_none() && !decided && (done || self.line.len() >= HEAD_BYTES) {
                decided = true;
                let head = &self.line[..self.line.len().min(HEAD_BYTES)];
                message = holds_message(head);
                if let Head::Skip { message } = classify(head) {
                    skipping = Some(message);
                    self.line.clear();
                }
            }
            if done {
                return Ok(match skipping {
                    Some(message) => Line::Skipped { message },
                    None => Line::Parse,
                });
            }
        }
    }
}

fn offer<T>(
    message: &StoredMessage,
    visit: &mut impl FnMut(SavedMessage<'_>) -> Option<T>,
) -> Option<T> {
    match message {
        StoredMessage::User {
            content,
            images,
            pinned,
            ..
        } if is_rewindable_user_prompt(content, images, *pinned) => visit(SavedMessage {
            role: SavedRole::User,
            text: content,
            tools: Vec::new(),
        }),
        StoredMessage::Assistant {
            content,
            tool_calls,
            ..
        } => visit(SavedMessage {
            role: SavedRole::Assistant,
            text: content.as_deref().unwrap_or(""),
            tools: tool_calls
                .iter()
                .map(|call| call.function_name.as_str())
                .collect(),
        }),
        _ => None,
    }
}

fn keep<T>(kept: &mut Vec<Option<T>>, result: Option<T>) -> Option<usize> {
    let result = result?;
    kept.push(Some(result));
    Some(kept.len() - 1)
}

/// Mirrors how the transcript fold applies a conversation cut. Only a
/// truncate drops what was said after the cut; the summarizing kinds replace
/// messages with a summary, so what was said stays searchable.
fn apply_rewind<T>(
    slots: &mut Vec<(bool, Option<usize>)>,
    kept: &mut [Option<T>],
    rewind: &SessionRewindRecord,
) {
    let Some(conversation) = &rewind.conversation else {
        return;
    };
    let summary = conversation.summary.is_some();
    let kept_messages = usize::try_from(rewind.kept_messages)
        .unwrap_or(usize::MAX)
        .min(slots.len());
    match conversation.kind.as_str() {
        "truncate" => {
            for (_, result) in slots.drain(kept_messages..) {
                if let Some(index) = result {
                    kept[index] = None;
                }
            }
            if summary {
                slots.push((true, None));
            }
        }
        "summarize_from" => {
            slots.truncate(kept_messages);
            if summary {
                slots.push((true, None));
            }
        }
        "summarize_up_to" => {
            let dropped = usize::try_from(rewind.dropped_messages)
                .unwrap_or(usize::MAX)
                .min(slots.len());
            slots.drain(..dropped);
            if summary {
                let at = slots.iter().take_while(|(system, _)| *system).count();
                slots.insert(at, (true, None));
            }
        }
        _ => {}
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The text of the string value right after the first `prefix` in `head`,
/// and where it ends.
fn value_after<'a>(head: &'a [u8], prefix: &[u8]) -> Option<(&'a [u8], usize)> {
    let start = head
        .windows(prefix.len())
        .position(|window| window == prefix)?
        + prefix.len();
    let end = start + head[start..].iter().position(|byte| *byte == b'"')?;
    Some((&head[start..end], end))
}

const TYPE_KEY: &[u8] = br#""type":""#;

/// The record type, looking inside an image-asset envelope, and the offset
/// in `head` where the rest of the record follows.
fn record_type(head: &[u8]) -> Option<(&[u8], usize)> {
    if !head.starts_with(br#"{"type":""#) {
        return None;
    }
    let (outer, end) = value_after(head, TYPE_KEY)?;
    if outer == b"session.record_with_assets" {
        let (inner, inner_end) = value_after(&head[end..], br#""record":{"type":""#)?;
        return Some((inner, end + inner_end));
    }
    Some((outer, end))
}

/// The event type of a semantic event record, when its head shows it.
fn event_type(head: &[u8], after_record_type: usize) -> Option<&[u8]> {
    value_after(&head[after_record_type..], TYPE_KEY).map(|(value, _)| value)
}

fn holds_message(head: &[u8]) -> bool {
    match record_type(head) {
        Some((b"conversation.message", _)) => true,
        Some((b"event.semantic", end)) => {
            event_type(head, end) == Some(b"model.response.completed".as_slice())
        }
        _ => false,
    }
}

fn classify(head: &[u8]) -> Head {
    match record_type(head) {
        // A line in an unexpected shape is parsed; parsing decides.
        None => Head::Parse,
        Some((b"conversation.message", _)) if contains(head, br#""message":{"role":"tool""#) => {
            Head::Skip { message: true }
        }
        Some((
            b"session.meta"
            | b"conversation.message"
            | b"session.rewind"
            | b"context.manual_compaction_snapshot",
            _,
        )) => Head::Parse,
        Some((b"event.semantic", end)) => match event_type(head, end) {
            Some(b"model.response.completed") | None => Head::Parse,
            Some(_) => Head::Skip { message: false },
        },
        Some(_) => Head::Skip { message: false },
    }
}
