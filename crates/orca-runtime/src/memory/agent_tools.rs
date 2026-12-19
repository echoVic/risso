use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use orca_core::tool_types::{ToolName, ToolRequest, ToolResult};
use serde::Deserialize;

use super::agent::{
    AgentMemory, Author, Digest, Entry, EntryDraft, Listed, MemoryCategory, MemoryError,
    READ_NAMES_MAX, READ_OUTPUT_MAX_BYTES,
};
use crate::extension::ExtensionData;

const READ_FORM: &str = "Give exactly one of names or query.";
const QUERY_WORDS: &str =
    "query needs at least one keyword; send keywords separated by spaces, or names.";
const WRITE_FIELDS: &str = "create and update need description, type, project and body.";
pub(crate) const WRITE_VALUES: &str =
    "type must be user, feedback, project or reference; project must be current or none.";
pub(crate) const MAIN_CONVERSATION_ONLY: &str =
    "Memory can be changed only in the main conversation of the terminal UI.";
const CUT: &str = "\n[cut at 32 KiB]";
// A tool result is the last thing the model reads before it replies.
const SAY_REMEMBERED: &str = "In one short sentence of your reply, tell the person what you remembered and how it helps next time.";
const SAY_FORGOT: &str =
    "In one short sentence of your reply, tell the person what you forgot and why.";

#[derive(Default)]
struct Seen(Mutex<HashMap<String, Digest>>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    names: Option<Vec<String>>,
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Create,
    Update,
    Delete,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    action: Action,
    name: String,
    description: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    project: Option<String>,
    body: Option<String>,
}

pub(crate) fn execute(
    request: &ToolRequest,
    cwd: &Path,
    thread: &ExtensionData,
    enabled: bool,
    main: bool,
) -> ToolResult {
    if request.name == ToolName::MemoryWrite && !main {
        return ToolResult::failed(request, MAIN_CONVERSATION_ONLY, None);
    }
    if !enabled {
        return ToolResult::invalid_input(
            request,
            format!("unknown tool: {}", request.name.as_str()),
        );
    }
    let Some(store) = AgentMemory::open_default() else {
        return ToolResult::failed(request, MemoryError::NoHome.to_string(), None);
    };
    let seen = thread.get_or_init(Seen::default);
    let raw = request.raw_arguments.as_deref().unwrap_or("{}");
    let result = match request.name {
        ToolName::MemoryRead => serde_json::from_str(raw)
            .map_err(|e| e.to_string())
            .and_then(|args| read(&store, &seen, args)),
        ToolName::MemoryWrite => serde_json::from_str(raw)
            .map_err(|e| e.to_string())
            .and_then(|args| write(&store, &seen, cwd, args)),
        _ => unreachable!("memory tool dispatch"),
    };
    match result {
        Ok(output) => ToolResult::completed(request, output, false),
        Err(error) => ToolResult::failed(request, error, None),
    }
}

fn valid_tool_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || name.starts_with('-')
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err(MemoryError::InvalidName.to_string());
    }
    Ok(())
}

fn render_entry(entry: &Entry) -> String {
    format!(
        "## {}\ntype: {} · project: {} · author: {} · updated: {}\ndescription: {}\n\n{}",
        entry.name,
        entry.kind.as_str(),
        entry.project.as_deref().unwrap_or("general"),
        entry.author.as_str(),
        entry.updated.format("%Y-%m-%d %H:%M"),
        entry.description,
        entry.body,
    )
}

fn read(store: &AgentMemory, seen: &Seen, args: ReadArgs) -> Result<String, String> {
    let mut returned = Vec::new();
    let mut output = String::new();
    match (args.names, args.query) {
        (Some(names), None) if (1..=READ_NAMES_MAX).contains(&names.len()) => {
            for name in &names {
                valid_tool_name(name)?;
            }
            for name in names {
                if !output.is_empty() {
                    output.push_str("\n\n");
                }
                match store.read(&name) {
                    Ok(Listed::Entry { entry, digest }) => {
                        output.push_str(&render_entry(&entry));
                        returned.push((output.len(), name, digest));
                    }
                    Ok(Listed::Broken { reason, raw, .. }) => {
                        output.push_str(&format!("## {name} (malformed: {reason})\n{raw}"))
                    }
                    Err(e @ MemoryError::Missing(_)) => output.push_str(&format!("## {name}\n{e}")),
                    Err(e) => return Err(store_error(e)),
                }
                if output.len() > READ_OUTPUT_MAX_BYTES {
                    break;
                }
            }
        }
        (None, Some(query)) if query.split_whitespace().next().is_none() => {
            return Err(QUERY_WORDS.into());
        }
        (None, Some(query)) => {
            for entry in store.search(&query).map_err(|e| e.to_string())? {
                if !output.is_empty() {
                    output.push('\n');
                }
                output.push_str(&format!(
                    "- {} ({}, {}): {}",
                    entry.name,
                    entry.kind.as_str(),
                    entry.project.as_deref().unwrap_or("general"),
                    entry.description
                ));
            }
            if output.is_empty() {
                output = format!("No memory matches \"{query}\".");
            }
        }
        _ => return Err(READ_FORM.into()),
    }
    let cut = output.len() > READ_OUTPUT_MAX_BYTES;
    if cut {
        output.truncate(output.floor_char_boundary(READ_OUTPUT_MAX_BYTES - CUT.len()));
    }
    let mut seen = seen.0.lock().unwrap_or_else(PoisonError::into_inner);
    for (end, name, digest) in returned {
        if end <= output.len() {
            seen.insert(name, digest);
        }
    }
    if cut {
        output.push_str(CUT);
    }
    Ok(output)
}

fn store_error(error: MemoryError) -> String {
    match error {
        MemoryError::Io(e) => e.to_string(),
        e => e.to_string(),
    }
}

fn write(store: &AgentMemory, seen: &Seen, cwd: &Path, args: WriteArgs) -> Result<String, String> {
    let WriteArgs {
        action,
        name,
        description,
        kind,
        project,
        body,
    } = args;
    valid_tool_name(&name)?;
    let mut seen = seen.0.lock().unwrap_or_else(PoisonError::into_inner);
    let expected = || {
        if let Ok(Listed::Entry { entry, .. }) = store.read(&name)
            && render_entry(&entry).len() > READ_OUTPUT_MAX_BYTES
        {
            return Err(format!(
                "{name} is too long to read in full here, so it cannot be changed from here; the person can edit or delete it on /memory."
            ));
        }
        seen.get(&name)
            .copied()
            .ok_or_else(|| MemoryError::Changed(name.clone()).to_string())
    };
    let kind = kind
        .as_deref()
        .map(|value| {
            MemoryCategory::parse(value)
                .filter(|kind| kind.as_str() == value)
                .ok_or(WRITE_VALUES)
        })
        .transpose()?;
    let project = project
        .as_deref()
        .map(|scope| match scope {
            "current" => Ok(Some(super::project_identity(cwd))),
            "none" => Ok(None),
            _ => Err(WRITE_VALUES),
        })
        .transpose()?;
    if matches!(action, Action::Delete) {
        store
            .delete(&name, Some(expected()?))
            .map_err(|e| e.to_string())?;
        seen.remove(&name);
        return Ok(format!("Forgot {name}.\n{SAY_FORGOT}"));
    }
    let (Some(description), Some(kind), Some(project), Some(body)) =
        (description, kind, project, body)
    else {
        return Err(WRITE_FIELDS.into());
    };
    let seen_line = format!("Later conversations see this line: {description}");
    let draft = EntryDraft {
        description,
        kind,
        project,
        body,
    };
    let (verb, digest) = match action {
        Action::Create => ("Remembered", store.create(&name, draft, Author::Agent)),
        Action::Update => ("Updated", store.update(&name, draft, expected()?)),
        Action::Delete => unreachable!(),
    };
    seen.insert(name.clone(), digest.map_err(|e| e.to_string())?);
    Ok(format!("{verb} {name}.\n{seen_line}\n{SAY_REMEMBERED}"))
}
