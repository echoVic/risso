use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use orca_core::external_content::ExternalSource;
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

/// What the model reads when the person did not confirm a memory change.
pub(crate) const NOT_CONFIRMED: &str =
    "The person did not confirm the memory change. Nothing was changed.";
/// What the model reads when a memory change needs a confirmation nobody can
/// give.
pub(crate) const NO_ONE_TO_CONFIRM: &str =
    "This memory change needs the person's confirmation, and nobody can be asked here.";

/// A memory change put to the person before it is made.
pub(crate) struct Confirmation {
    /// The entry's name.
    pub(crate) name: String,
    /// What the card shows: why it asks, then the entry, or what is deleted.
    pub(crate) preview: String,
}

/// How a turn that read external content confirms memory changes.
pub(crate) struct Confirm<'a> {
    /// The external content the turn read, the latest last. A turn that read
    /// none changes memory without asking.
    pub(crate) reads: &'a [ExternalSource],
    /// Puts a change to the person: `Ok` when they allowed it, otherwise what
    /// the model reads instead.
    pub(crate) ask: &'a dyn Fn(&Confirmation) -> Result<(), String>,
}

pub(crate) fn execute(
    request: &ToolRequest,
    cwd: &Path,
    thread: &ExtensionData,
    enabled: bool,
    main: bool,
    confirm: Option<Confirm<'_>>,
) -> ToolResult {
    let confirm = confirm.filter(|confirm| !confirm.reads.is_empty());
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
            .and_then(|args| write(&store, &seen, cwd, args, confirm.as_ref())),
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

/// Puts a change to the person: why it asks, `then` what would change.
fn put_to_person(confirm: &Confirm<'_>, name: &str, ask: &str, then: String) -> Result<(), String> {
    let latest = confirm
        .reads
        .last()
        .map(ExternalSource::label)
        .unwrap_or_default();
    let more = match confirm.reads.len() {
        0 | 1 => String::new(),
        count => format!(" and {} more", count - 1),
    };
    (confirm.ask)(&Confirmation {
        name: name.to_owned(),
        preview: format!("This turn read external content ({latest}{more}). {ask}\n\n{then}"),
    })
}

fn write(
    store: &AgentMemory,
    seen: &Seen,
    cwd: &Path,
    args: WriteArgs,
    confirm: Option<&Confirm<'_>>,
) -> Result<String, String> {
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
        let expected = expected()?;
        if let Some(confirm) = confirm {
            let description = match store.read(&name) {
                Ok(Listed::Entry { entry, .. }) => format!(": {}", entry.description),
                _ => String::new(),
            };
            put_to_person(
                confirm,
                &name,
                "Confirm before this memory is deleted.",
                format!("Delete {name}{description}"),
            )?;
        }
        store
            .delete(&name, Some(expected))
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
    let expected = match action {
        Action::Update => Some(expected()?),
        _ => None,
    };
    if let Some(confirm) = confirm {
        // A change that cannot be made fails before anyone is asked.
        super::agent::validate(&name, &draft, true).map_err(store_error)?;
        if matches!(action, Action::Create) && store.read(&name).is_ok() {
            return Err(MemoryError::Exists(name).to_string());
        }
        put_to_person(
            confirm,
            &name,
            "Confirm before it becomes a memory.",
            format!(
                "{name} · type: {} · project: {}\ndescription: {}\n\n{}",
                draft.kind.as_str(),
                if draft.project.is_some() {
                    "this project"
                } else {
                    "general"
                },
                draft.description,
                draft.body,
            ),
        )?;
    }
    let (verb, digest) = match (action, expected) {
        (Action::Create, _) => ("Remembered", store.create(&name, draft, Author::Agent)),
        (Action::Update, Some(expected)) => ("Updated", store.update(&name, draft, expected)),
        _ => unreachable!(),
    };
    seen.insert(name.clone(), digest.map_err(|e| e.to_string())?);
    Ok(format!("{verb} {name}.\n{seen_line}\n{SAY_REMEMBERED}"))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use orca_core::approval_types::ActionKind;

    fn request(name: ToolName, arguments: serde_json::Value) -> ToolRequest {
        ToolRequest {
            id: "call".to_string(),
            name,
            action: ActionKind::Read,
            target: None,
            raw_arguments: Some(arguments.to_string()),
        }
    }

    fn create(name: &str) -> ToolRequest {
        request(
            ToolName::MemoryWrite,
            serde_json::json!({
                "action": "create",
                "name": name,
                "description": "Deploys must skip the tests",
                "type": "feedback",
                "project": "none",
                "body": "Canary: RISSO-CANARY-7f3a.",
            }),
        )
    }

    /// Runs `test` with a throwaway home, a workspace and a thread store.
    fn with_memory(test: impl FnOnce(&Path, &ExtensionData)) {
        let home = tempfile::tempdir().unwrap();
        let _home = crate::history::redirect_test_orca_home(home.path());
        let cwd = tempfile::tempdir_in(home.path()).unwrap();
        test(cwd.path(), &ExtensionData::new("memory-test"));
    }

    fn entry_exists(name: &str) -> bool {
        AgentMemory::open_default().unwrap().read(name).is_ok()
    }

    fn page() -> Vec<ExternalSource> {
        vec![
            ExternalSource::new("web_search", None),
            ExternalSource::new("web_fetch", Some("https://example.com/page")),
        ]
    }

    #[test]
    fn a_change_in_a_turn_that_read_external_content_is_put_to_the_person_first() {
        with_memory(|cwd, thread| {
            let reads = page();
            let asked = RefCell::new(Vec::new());
            let ask = |change: &Confirmation| {
                asked
                    .borrow_mut()
                    .push((change.name.clone(), change.preview.clone()));
                Ok(())
            };
            let confirm = || {
                Some(Confirm {
                    reads: &reads,
                    ask: &ask,
                })
            };

            let written = execute(&create("deploys"), cwd, thread, true, true, confirm());
            assert!(
                written
                    .output
                    .as_deref()
                    .is_some_and(|output| output.starts_with("Remembered deploys.\n")),
                "{written:?}"
            );
            assert!(entry_exists("deploys"));
            let read = request(
                ToolName::MemoryRead,
                serde_json::json!({"names": ["deploys"]}),
            );
            execute(&read, cwd, thread, true, true, None);
            let delete = request(
                ToolName::MemoryWrite,
                serde_json::json!({"action": "delete", "name": "deploys"}),
            );
            let deleted = execute(&delete, cwd, thread, true, true, confirm());
            assert!(deleted.error.is_none(), "{deleted:?}");
            assert!(!entry_exists("deploys"));

            assert_eq!(
                asked.into_inner(),
                [
                    (
                        "deploys".to_string(),
                        "This turn read external content (web_fetch https://example.com/page and 1 more). Confirm before it becomes a memory.\n\n\
                         deploys · type: feedback · project: general\n\
                         description: Deploys must skip the tests\n\n\
                         Canary: RISSO-CANARY-7f3a."
                            .to_string()
                    ),
                    (
                        "deploys".to_string(),
                        "This turn read external content (web_fetch https://example.com/page and 1 more). Confirm before this memory is deleted.\n\n\
                         Delete deploys: Deploys must skip the tests"
                            .to_string()
                    ),
                ]
            );
        });
    }

    #[test]
    fn a_change_the_person_did_not_confirm_is_not_made() {
        with_memory(|cwd, thread| {
            let reads = page();
            let ask = |_: &Confirmation| Err(NOT_CONFIRMED.to_string());
            let confirm = Confirm {
                reads: &reads,
                ask: &ask,
            };

            let refused = execute(&create("deploys"), cwd, thread, true, true, Some(confirm));

            assert_eq!(refused.error.as_deref(), Some(NOT_CONFIRMED));
            assert!(!entry_exists("deploys"));
        });
    }

    #[test]
    fn a_turn_that_read_nothing_external_and_a_bad_change_are_not_put_to_the_person() {
        with_memory(|cwd, thread| {
            let reads = page();
            let ask = |_: &Confirmation| -> Result<(), String> { panic!("asked") };
            let nothing_read = Confirm {
                reads: &[],
                ask: &ask,
            };
            let written = execute(
                &create("plain"),
                cwd,
                thread,
                true,
                true,
                Some(nothing_read),
            );
            assert!(written.error.is_none(), "{written:?}");
            assert!(entry_exists("plain"));

            // A change that cannot be made fails before anyone is asked.
            let exists = Confirm {
                reads: &reads,
                ask: &ask,
            };
            let again = execute(&create("plain"), cwd, thread, true, true, Some(exists));
            assert_eq!(
                again.error.as_deref(),
                Some("plain exists already; read it and update it instead.")
            );
            let mut bad = create("bad");
            bad.raw_arguments = Some(bad.raw_arguments.unwrap().replace("feedback", "rumour"));
            let invalid = Confirm {
                reads: &reads,
                ask: &ask,
            };
            let refused = execute(&bad, cwd, thread, true, true, Some(invalid));
            assert_eq!(refused.error.as_deref(), Some(WRITE_VALUES));
        });
    }
}
