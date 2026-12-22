//! `history_search`: the model searches the person's earlier conversations.
//!
//! Saved conversation files are read newest first, one line at a time,
//! through [`crate::thread_store::message_scan`]. Keywords match the way
//! `memory_read` matches them: split on spaces, ignoring case, more keywords
//! first, then the newest.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Local};
use orca_core::tool_types::{ToolRequest, ToolResult};
use serde::Deserialize;

use crate::thread_store::SessionMeta;
use crate::thread_store::message_scan::{
    ReadBudget, SavedConversationFile, SavedConversationReader, SavedMessage, SavedRole,
    saved_conversation_files,
};
use crate::thread_store::redact_sensitive_text;

/// Conversations listed, or messages shown for one `session_id`.
const RESULTS_MAX: usize = 10;
const OUTPUT_MAX_BYTES: usize = 32 * 1024;
const CUT: &str = "\n[cut at 32 KiB]";
/// Bytes one search reads at most, counted as decompressed lines, skipped
/// ones included.
const READ_MAX_BYTES: u64 = 128 * 1024 * 1024;

const QUERY_WORDS: &str = "query needs at least one keyword; send keywords separated by spaces.";
const HISTORY_OFF: &str =
    "History is off for this conversation, so past conversations are not searched.";
const NOTHING_SAVED: &str = "No past conversations are saved.";
const NOTHING_SAVED_HERE: &str =
    "No past conversations of this project are saved; scope \"all\" searches every project.";
const TRY_SCOPE_ALL: &str = "Try other keywords, or scope \"all\" to search every project.";
const TRY_OTHER: &str = "Try other keywords.";
const NARROW: &str = "Add keywords to narrow the search, or pass a session_id to see more of that conversation's matches.";
const READ_MORE: &str = "Search this conversation with other keywords to read other parts of it.";

/// How much of a matching message is quoted.
struct Shape {
    before: usize,
    after: usize,
    /// Characters per line.
    width: usize,
}

/// The best match of each listed conversation.
const SHORT: Shape = Shape {
    before: 1,
    after: 2,
    width: 160,
};
/// Each match within one conversation.
const LONG: Shape = Shape {
    before: 3,
    after: 8,
    width: 300,
};

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Scope {
    #[default]
    Project,
    All,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    query: String,
    #[serde(default)]
    scope: Scope,
    session_id: Option<String>,
}

/// Where a search runs from.
pub(crate) struct Search<'a> {
    /// The workspace of the conversation that searches.
    pub(crate) cwd: &'a Path,
    /// The conversation that searches and its root conversation; neither is
    /// searched.
    pub(crate) current: [&'a str; 2],
    /// Whether the conversation that searches is kept in history.
    pub(crate) history: bool,
}

pub(crate) fn execute(request: &ToolRequest, search: &Search<'_>, enabled: bool) -> ToolResult {
    if !enabled {
        return ToolResult::invalid_input(
            request,
            format!("unknown tool: {}", request.name.as_str()),
        );
    }
    let raw = request.raw_arguments.as_deref().unwrap_or("{}");
    match run(search, raw, READ_MAX_BYTES) {
        Ok(outcome) => ToolResult::completed(request, outcome.text, false),
        Err(error) => ToolResult::failed(request, error, None),
    }
}

struct Outcome {
    text: String,
    /// Conversations whose messages were read; tests check the early stop.
    #[cfg_attr(not(test), allow(dead_code))]
    scanned: usize,
}

impl Outcome {
    fn line(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            scanned: 0,
        }
    }
}

fn run(search: &Search<'_>, raw: &str, read_limit: u64) -> Result<Outcome, String> {
    let args: Args = serde_json::from_str(raw).map_err(|error| error.to_string())?;
    let words = keywords(&args.query);
    if words.is_empty() {
        return Err(QUERY_WORDS.into());
    }
    if !search.history {
        return Ok(Outcome::line(HISTORY_OFF));
    }
    let files = saved_conversation_files().map_err(|error| error.to_string())?;
    let mut budget = ReadBudget::new(read_limit);
    let query = Query {
        text: args.query.trim(),
        words: &words,
    };
    match args.session_id {
        Some(id) => one_conversation(search, &files, &query, id.trim(), &mut budget, read_limit),
        None => conversations(search, &files, &query, args.scope, &mut budget, read_limit),
    }
}

struct Query<'a> {
    text: &'a str,
    /// Lowercased, each once, in the order given.
    words: &'a [String],
}

fn keywords(query: &str) -> Vec<String> {
    let mut words = Vec::new();
    for word in query.split_whitespace().map(str::to_lowercase) {
        if !words.contains(&word) {
            words.push(word);
        }
    }
    words
}

/// A user prompt or assistant reply holding at least one keyword.
struct Found {
    role: SavedRole,
    /// Which keywords it holds, in query order.
    holds: Vec<bool>,
    count: usize,
    /// Its place among the conversation's prompts and replies.
    order: usize,
    excerpt: String,
}

fn match_message(
    message: SavedMessage<'_>,
    words: &[String],
    shape: &Shape,
    order: usize,
) -> Option<Found> {
    // A reply that echoes a page it read can hold external-data lines;
    // search and show the text people see, without them.
    let mut text = orca_core::external_content::unmark(message.text).into_owned();
    if !message.tools.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("[called {}]", message.tools.join(", ")));
    }
    let lower = text.to_lowercase();
    if !words.iter().any(|word| lower.contains(word.as_str())) {
        return None;
    }
    // Match on the masked text, so a keyword cannot probe for a secret.
    let text = redact_sensitive_text(&text);
    let lower = text.to_lowercase();
    let holds: Vec<bool> = words
        .iter()
        .map(|word| lower.contains(word.as_str()))
        .collect();
    let count = holds.iter().filter(|holds| **holds).count();
    (count > 0).then(|| Found {
        role: message.role,
        holds,
        count,
        order,
        excerpt: excerpt(&text, words, shape),
    })
}

/// A few lines around the line with the most keywords, each quoted with `> `.
fn excerpt(text: &str, words: &[String], shape: &Shape) -> String {
    let lines: Vec<&str> = text.lines().collect();
    // Keywords on the line, the line, and where its first keyword starts.
    let mut best = (0, 0, 0);
    for (index, line) in lines.iter().enumerate() {
        let lower = line.to_lowercase();
        let mut count = 0;
        let mut first = line.len();
        for word in words {
            if let Some(at) = lower.find(word.as_str()) {
                count += 1;
                first = first.min(original_offset(line, at));
            }
        }
        if count > best.0 {
            best = (count, index, first);
        }
    }
    let (_, center, at) = best;
    let start = center.saturating_sub(shape.before);
    let end = (center + shape.after + 1).min(lines.len());
    let mut quoted = String::new();
    for (index, line) in lines.iter().enumerate().take(end).skip(start) {
        let line = line.trim_end();
        if line.trim_start().is_empty() {
            continue;
        }
        let from = if index == center {
            at.min(line.len())
        } else {
            0
        };
        quoted.push_str("> ");
        quoted.push_str(&clip(line, from, shape.width));
        quoted.push('\n');
    }
    quoted
}

/// The byte offset in `line` of byte `lower_offset` of its lowercase form.
fn original_offset(line: &str, lower_offset: usize) -> usize {
    let mut lower = 0;
    for (index, character) in line.char_indices() {
        if lower >= lower_offset {
            return index;
        }
        lower += character.to_lowercase().map(char::len_utf8).sum::<usize>();
    }
    line.len()
}

/// At most `width` characters of `line`, starting a little before byte `at`.
fn clip(line: &str, at: usize, width: usize) -> String {
    let total = line.chars().count();
    if total <= width {
        return line.to_owned();
    }
    let at = line[..at].chars().count();
    let start = at.saturating_sub(width / 4).min(total - width);
    let mut clipped: String = line.chars().skip(start).take(width).collect();
    if start > 0 {
        clipped.insert(0, '…');
    }
    if start + width < total {
        clipped.push('…');
    }
    clipped
}

/// Whether `/resume` lists the conversation and it is not this one. Child
/// agent threads and scheduled runs belong to the conversation that started
/// them; the archive is not walked.
fn searchable(meta: &SessionMeta, search: &Search<'_>) -> bool {
    !search.current.contains(&meta.session_id.as_str()) && (meta.parent_id.is_none() || meta.forked)
}

struct Projects<'a> {
    cwd: &'a Path,
    canonical: Option<Option<PathBuf>>,
    known: HashMap<String, bool>,
}

impl<'a> Projects<'a> {
    fn new(cwd: &'a Path) -> Self {
        Self {
            cwd,
            canonical: None,
            known: HashMap::new(),
        }
    }

    /// Whether a conversation saved in `saved` belongs to this workspace.
    fn holds(&mut self, saved: &str) -> bool {
        if let Some(same) = self.known.get(saved) {
            return *same;
        }
        let path = Path::new(saved);
        let same = path == self.cwd || {
            let cwd = self.cwd;
            let canonical = self
                .canonical
                .get_or_insert_with(|| std::fs::canonicalize(cwd).ok());
            canonical
                .as_ref()
                .is_some_and(|cwd| std::fs::canonicalize(path).is_ok_and(|path| path == *cwd))
        };
        self.known.insert(saved.to_owned(), same);
        same
    }
}

struct Listed {
    meta: SessionMeta,
    modified: SystemTime,
    keywords: usize,
    messages: usize,
    best: Found,
}

fn conversations(
    search: &Search<'_>,
    files: &[SavedConversationFile],
    query: &Query<'_>,
    scope: Scope,
    budget: &mut ReadBudget,
    read_limit: u64,
) -> Result<Outcome, String> {
    let words = query.words;
    let mut projects = Projects::new(search.cwd);
    let mut seen = HashSet::new();
    let mut saved_anywhere = false;
    let mut saved_in_scope = false;
    let mut listed: Vec<Listed> = Vec::new();
    // Listed conversations holding every keyword. Once there are enough,
    // no older conversation can rank above them.
    let mut complete = 0;
    let mut scanned = 0;
    for file in files {
        if complete >= RESULTS_MAX || budget.exhausted {
            break;
        }
        let Ok(mut reader) = SavedConversationReader::open(&file.path, budget) else {
            continue;
        };
        let Ok(Some(meta)) = reader.meta() else {
            continue;
        };
        if !searchable(&meta, search) || !seen.insert(meta.session_id.clone()) {
            continue;
        }
        saved_anywhere = true;
        if scope == Scope::Project && !projects.holds(&meta.cwd) {
            continue;
        }
        saved_in_scope = true;
        scanned += 1;
        let mut order = 0;
        let Ok(found) = reader.messages(|message| {
            order += 1;
            match_message(message, words, &SHORT, order)
        }) else {
            continue;
        };
        let mut holds = vec![false; words.len()];
        for message in &found {
            for (all, one) in holds.iter_mut().zip(&message.holds) {
                *all |= *one;
            }
        }
        let keywords = holds.iter().filter(|holds| **holds).count();
        let messages = found.len();
        let Some(best) = found
            .into_iter()
            .max_by_key(|message| (message.count, message.order))
        else {
            continue;
        };
        if keywords == words.len() {
            complete += 1;
        }
        listed.push(Listed {
            meta,
            modified: file.modified,
            keywords,
            messages,
            best,
        });
    }
    // Stable: the newest stays first among equals.
    listed.sort_by_key(|listed| std::cmp::Reverse(listed.keywords));
    listed.truncate(RESULTS_MAX);

    let stopped = budget.exhausted.then(|| {
        format!(
            "Stopped after reading {} of saved conversations; older conversations were not searched.",
            size(read_limit)
        )
    });
    if listed.is_empty() && stopped.is_none() && !saved_in_scope {
        let text = if scope == Scope::Project && saved_anywhere {
            NOTHING_SAVED_HERE
        } else {
            NOTHING_SAVED
        };
        return Ok(Outcome {
            text: text.to_owned(),
            scanned,
        });
    }
    if listed.is_empty() {
        let mut text = match scope {
            Scope::Project => format!(
                "No past conversation of this project matches \"{}\".",
                query.text
            ),
            Scope::All => format!("No past conversation matches \"{}\".", query.text),
        };
        for line in stopped.iter().map(String::as_str).chain([match scope {
            Scope::Project => TRY_SCOPE_ALL,
            Scope::All => TRY_OTHER,
        }]) {
            text.push('\n');
            text.push_str(line);
        }
        return Ok(Outcome { text, scanned });
    }
    let mut body = String::new();
    for (index, entry) in listed.iter().enumerate() {
        if index > 0 {
            body.push('\n');
        }
        body.push_str(&heading(&entry.meta, entry.modified));
        if scope == Scope::All {
            body.push_str(&format!("project: {}\n", entry.meta.cwd));
        }
        body.push_str(&counts(entry.keywords, words.len(), entry.messages));
        body.push('\n');
        push_found(&mut body, &entry.best);
    }
    Ok(Outcome {
        text: bounded(body, stopped.as_deref(), NARROW),
        scanned,
    })
}

fn one_conversation(
    search: &Search<'_>,
    files: &[SavedConversationFile],
    query: &Query<'_>,
    id: &str,
    budget: &mut ReadBudget,
    read_limit: u64,
) -> Result<Outcome, String> {
    if search.current.contains(&id) {
        return Err(format!(
            "session_id \"{id}\" is the current conversation, which is not searched."
        ));
    }
    // File names carry the session id; look there first.
    let named = |file: &&SavedConversationFile| {
        file.path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains(id))
    };
    let candidates = files
        .iter()
        .filter(named)
        .chain(files.iter().filter(|file| !named(file)));
    for file in candidates {
        if budget.exhausted {
            break;
        }
        let Ok(mut reader) = SavedConversationReader::open(&file.path, budget) else {
            continue;
        };
        let Ok(Some(meta)) = reader.meta() else {
            continue;
        };
        if meta.session_id != id {
            continue;
        }
        if !searchable(&meta, search) {
            break;
        }
        let mut order = 0;
        let mut found = reader
            .messages(|message| {
                order += 1;
                match_message(message, query.words, &LONG, order)
            })
            .map_err(|error| error.to_string())?;
        let matching = found.len();
        found.sort_by_key(|message| std::cmp::Reverse((message.count, message.order)));
        found.truncate(RESULTS_MAX);
        found.sort_by_key(|message| message.order);
        let keywords = (0..query.words.len())
            .filter(|index| found.iter().any(|message| message.holds[*index]))
            .count();

        let mut body = heading(&meta, file.modified);
        if !Projects::new(search.cwd).holds(&meta.cwd) {
            body.push_str(&format!("project: {}\n", meta.cwd));
        }
        if found.is_empty() {
            body.push_str(&format!(
                "No message in this conversation matches \"{}\".\n",
                query.text
            ));
        } else {
            body.push_str(&counts(keywords, query.words.len(), matching));
            if matching > found.len() {
                body.push_str(&format!(" · showing {}", found.len()));
            }
            body.push('\n');
            for (index, message) in found.iter().enumerate() {
                if index > 0 {
                    body.push('\n');
                }
                push_found(&mut body, message);
            }
        }
        let stopped = budget.exhausted.then(|| {
            format!(
                "Stopped after reading {}; the rest of this conversation was not searched.",
                size(read_limit)
            )
        });
        return Ok(Outcome {
            text: bounded(body, stopped.as_deref(), READ_MORE),
            scanned: 1,
        });
    }
    Err(format!("No saved conversation has session_id \"{id}\"."))
}

fn heading(meta: &SessionMeta, modified: SystemTime) -> String {
    format!(
        "## {} · {} · {}\n",
        meta.session_id,
        DateTime::<Local>::from(modified).format("%Y-%m-%d %H:%M"),
        redact_sensitive_text(&meta.title),
    )
}

fn counts(keywords: usize, words: usize, messages: usize) -> String {
    if words > 1 {
        format!("keywords: {keywords} of {words} · matching messages: {messages}")
    } else {
        format!("matching messages: {messages}")
    }
}

fn push_found(body: &mut String, found: &Found) {
    body.push_str(match found.role {
        SavedRole::User => "user:\n",
        SavedRole::Assistant => "assistant:\n",
    });
    body.push_str(&found.excerpt);
}

fn size(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{} MiB", bytes / MIB)
    } else {
        format!("{} KiB", bytes.div_ceil(1024))
    }
}

/// `body`, cut to fit 32 KiB with the closing lines, then the closing lines.
fn bounded(mut body: String, stopped: Option<&str>, closing: &str) -> String {
    let mut tail = String::from("\n");
    for line in stopped.into_iter().chain([closing]) {
        tail.push_str(line);
        tail.push('\n');
    }
    tail.pop();
    let room = OUTPUT_MAX_BYTES - tail.len();
    if body.len() > room {
        body.truncate(body.floor_char_boundary(room - CUT.len() - 1));
        body.push_str(CUT);
        body.push('\n');
    }
    body.push_str(&tail);
    body
}

#[cfg(test)]
#[path = "history_search_tests.rs"]
mod tests;
