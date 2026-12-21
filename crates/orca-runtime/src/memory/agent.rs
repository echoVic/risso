//! File-backed memory for one agent. Readers use atomic entry snapshots and writers
//! compare and publish under the same agent-wide lock.

// The prompt, tools and memory page consume this crate-private API in phase two.
#![allow(dead_code)]

use std::cmp::Ordering;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, FixedOffset, Local, SecondsFormat};
use orca_core::frontmatter;
use orca_platform::PlatformError;
use orca_platform::fs::{
    AtomicWritePolicy, ExclusiveFileLock, atomic_write, open_nofollow_nonblocking,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub(crate) use super::agent_import::SkippedNoteRemoval;
pub(crate) use super::auto::MemoryCategory;
pub(crate) const DEFAULT_AGENT: &str = "default";
pub(crate) const INDEX_MAX_BYTES: usize = 12 * 1024;
pub(crate) const READ_NAMES_MAX: usize = 10;
pub(crate) const SEARCH_RESULTS_MAX: usize = 20;
pub(crate) const READ_OUTPUT_MAX_BYTES: usize = 32 * 1024;
const FILE_LIMIT: usize = 64 * 1024;
const BODY_LIMIT: usize = 4 * 1024;
const NAME_LIMIT: usize = 64;
const DESCRIPTION_LIMIT: usize = 120;
const ENTRY_LIMIT: usize = 200;
pub(crate) type Digest = [u8; 32];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Author {
    Agent,
    Person,
}
impl Author {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Person => "person",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: MemoryCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub author: Author,
    #[serde(serialize_with = "seconds")]
    pub created: DateTime<FixedOffset>,
    #[serde(serialize_with = "seconds")]
    pub updated: DateTime<FixedOffset>,
    #[serde(skip)]
    pub body: String,
}
impl Entry {
    /// The entry's line in the `<memory>` index.
    pub(crate) fn index_line(&self) -> String {
        let scope = if self.project.is_some() {
            ", this project"
        } else {
            ""
        };
        let author = if self.author == Author::Person {
            ", by person"
        } else {
            ""
        };
        format!(
            "- {} ({}{scope}{author}): {}",
            self.name,
            self.kind.as_str(),
            self.description
        )
    }
}
fn seconds<S: serde::Serializer>(
    time: &DateTime<FixedOffset>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&time.to_rfc3339_opts(SecondsFormat::Secs, false))
}

pub(crate) struct EntryDraft {
    pub description: String,
    pub kind: MemoryCategory,
    pub project: Option<String>,
    pub body: String,
}
#[derive(Debug)]
pub(crate) enum Listed {
    Entry {
        entry: Entry,
        digest: Digest,
    },
    Broken {
        name: String,
        reason: String,
        raw: String,
    },
}
impl Listed {
    fn name(&self) -> &str {
        match self {
            Self::Entry { entry, .. } => &entry.name,
            Self::Broken { name, .. } => name,
        }
    }
    fn order(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Entry { entry: a, .. }, Self::Entry { entry: b, .. }) => {
                b.updated.cmp(&a.updated).then_with(|| a.name.cmp(&b.name))
            }
            (Self::Entry { .. }, Self::Broken { .. }) => Ordering::Less,
            (Self::Broken { .. }, Self::Entry { .. }) => Ordering::Greater,
            (Self::Broken { name: a, .. }, Self::Broken { name: b, .. }) => a.cmp(b),
        }
    }
}
#[derive(Debug)]
pub(crate) enum Remembered {
    Saved { name: String, path: PathBuf },
    Already { name: String, path: PathBuf },
}

/// The memory page lists both kinds of import failure. Only file failures
/// (item is false) whose notes are not in agent memory keep the legacy source
/// in the prompt.
#[derive(Debug)]
pub(crate) struct ImportFailure {
    pub source: PathBuf,
    pub reason: String,
    pub item: bool,
    /// For a file failure, whether the file's notes are in agent memory all
    /// the same, as when only syncing its directory failed after a removal.
    /// The prompt then does not fall back to the file.
    pub in_memory: bool,
    /// For a note skipped as a secret, the id that removes it from its old
    /// file with `AgentMemory::remove_skipped_note`.
    pub removable: Option<String>,
}

pub(crate) struct MemoryIndex {
    pub lines: String,
    pub listed: usize,
    pub omitted: usize,
}
#[derive(Debug)]
pub(crate) enum MemoryError {
    InvalidName,
    Description,
    Body,
    FileSize,
    Secret,
    Full,
    Exists(String),
    Missing(String),
    Broken(String, String),
    Changed(String),
    NoHome,
    Io(io::Error),
}
impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
        Self::InvalidName=>f.write_str("Memory names use lowercase letters, digits and hyphens, start with a letter or digit, and have at most 64 characters."),
        Self::Description=>f.write_str("The description must be one non-empty line of at most 120 characters."),
        Self::Body=>f.write_str("The body must be at most 4 KiB."),
        Self::FileSize=>f.write_str("too large for one entry (over 64 KiB)"),
        Self::Secret=>f.write_str("This looks like it contains a secret; memory does not keep secrets."),
        Self::Full=>f.write_str("Memory holds 200 entries already; merge or delete some first."),
        Self::Exists(name)=>write!(f,"{name} exists already; read it and update it instead."),
        Self::Missing(name)=>write!(f,"There is no memory named {name}."),
        Self::Broken(name,reason)=>write!(f,"{name} is malformed ({reason}); the person can fix or delete it in /memory."),
        Self::Changed(name)=>write!(f,"{name} changed since you last read it, or you have not read it; read it again before changing it."),
        Self::NoHome=>f.write_str("cannot determine RISSO_HOME (or ORCA_HOME) or home directory"),
        Self::Io(e)=>write!(f,"memory could not be saved: {e}"),
    }
    }
}
impl std::error::Error for MemoryError {}
impl From<io::Error> for MemoryError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
fn platform_io(e: PlatformError) -> io::Error {
    match e {
        PlatformError::Io { kind, .. } => io::Error::new(kind, e),
        _ => io::Error::other(e),
    }
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_LIMIT
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn safe_stem(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && Path::new(name).file_name().is_some_and(|n| n == name)
}
fn valid_description(description: &str) -> bool {
    !description.trim().is_empty()
        && !description.contains(['\r', '\n'])
        && description.chars().count() <= DESCRIPTION_LIMIT
}

/// The name and entry `remember` makes of a note's text.
fn note_draft(text: &str, project: Option<String>) -> (String, EntryDraft) {
    let body = text.trim().replace("\r\n", "\n");
    let base = format!("note-{}", &super::sha256_hex(body.as_bytes())[..8]);
    let draft = EntryDraft {
        description: body
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(DESCRIPTION_LIMIT)
            .collect(),
        kind: if project.is_some() {
            MemoryCategory::Project
        } else {
            MemoryCategory::User
        },
        project,
        body,
    };
    (base, draft)
}

/// Whether the import would skip `text` as a secret, by the check it uses.
pub(super) fn refused_as_secret(text: &str) -> bool {
    let (base, draft) = note_draft(text, None);
    matches!(validate(&base, &draft, false), Err(MemoryError::Secret))
}

pub(super) fn validate(
    name: &str,
    draft: &EntryDraft,
    limit_body: bool,
) -> Result<(), MemoryError> {
    if !valid_name(name) {
        return Err(MemoryError::InvalidName);
    }
    if !valid_description(&draft.description) {
        return Err(MemoryError::Description);
    }
    if limit_body && draft.body.len() > BODY_LIMIT {
        return Err(MemoryError::Body);
    }
    if [name, &draft.description, &draft.body]
        .iter()
        .any(|s| crate::thread_store::redact_sensitive_text(s) != *s)
    {
        return Err(MemoryError::Secret);
    }
    Ok(())
}

pub(crate) struct AgentMemory {
    pub(super) root: PathBuf,
    agent: String,
    clock: Arc<dyn Fn() -> DateTime<FixedOffset> + Send + Sync>,
}
impl AgentMemory {
    pub(crate) fn open(memory_root: &Path, agent: &str) -> Self {
        Self {
            root: memory_root.into(),
            agent: agent.into(),
            clock: Arc::new(|| Local::now().fixed_offset()),
        }
    }
    pub(crate) fn open_default() -> Option<Self> {
        super::memory_root().map(|p| Self::open(&p, DEFAULT_AGENT))
    }
    pub(super) fn directory(&self) -> PathBuf {
        self.root.join("agents").join(&self.agent)
    }
    pub(crate) fn entries_dir(&self) -> PathBuf {
        self.directory().join("entries")
    }
    fn path(&self, name: &str) -> PathBuf {
        self.entries_dir().join(format!("{name}.md"))
    }
    pub(crate) fn set_clock(
        &mut self,
        clock: Arc<dyn Fn() -> DateTime<FixedOffset> + Send + Sync>,
    ) {
        self.clock = clock;
    }
    pub(super) fn lock(&self) -> io::Result<ExclusiveFileLock> {
        ExclusiveFileLock::acquire(&self.directory().join(".lock")).map_err(platform_io)
    }

    pub(crate) fn list(&self) -> io::Result<Vec<Listed>> {
        let files = match fs::read_dir(self.entries_dir()) {
            Ok(files) => files,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut items = Vec::new();
        for file in files {
            let file = file?;
            let filename = file.file_name();
            let Some(name) = filename.to_str().and_then(|s| s.strip_suffix(".md")) else {
                continue;
            };
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            let file_type = match file.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    items.push(Listed::Broken {
                        name: name.into(),
                        reason: format!("cannot be read: {}", error.kind()),
                        raw: String::new(),
                    });
                    continue;
                }
            };
            if file_type.is_dir() {
                continue;
            }
            match load(&file.path(), name, false) {
                Ok(item) => items.push(item),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => items.push(Listed::Broken {
                    name: name.into(),
                    reason: format!("cannot be read: {}", e.kind()),
                    raw: String::new(),
                }),
            }
        }
        items.sort_by(Listed::order);
        Ok(items)
    }
    pub(crate) fn read(&self, name: &str) -> Result<Listed, MemoryError> {
        if !safe_stem(name) {
            return Err(MemoryError::InvalidName);
        }
        load(&self.path(name), name, true).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                if valid_name(name) {
                    MemoryError::Missing(name.into())
                } else {
                    MemoryError::InvalidName
                }
            } else {
                e.into()
            }
        })
    }
    fn checked(&self, name: &str, expected: Digest) -> Result<Entry, MemoryError> {
        match self.read(name)? {
            Listed::Broken { reason, .. } => Err(MemoryError::Broken(name.into(), reason)),
            Listed::Entry { digest, .. } if digest != expected => {
                Err(MemoryError::Changed(name.into()))
            }
            Listed::Entry { entry, .. } => Ok(entry),
        }
    }
    pub(crate) fn create(
        &self,
        name: &str,
        draft: EntryDraft,
        author: Author,
    ) -> Result<Digest, MemoryError> {
        validate(name, &draft, true)?;
        let _lock = self.lock()?;
        let entries = self.list()?;
        if entries.iter().any(|e| e.name().eq_ignore_ascii_case(name)) {
            return Err(MemoryError::Exists(name.into()));
        }
        check_capacity(&entries)?;
        let now = (self.clock)();
        let text = Self::render_entry(name, draft, author, now, now)?;
        self.save(name, &text)
    }
    pub(crate) fn update(
        &self,
        name: &str,
        draft: EntryDraft,
        expected: Digest,
    ) -> Result<Digest, MemoryError> {
        validate(name, &draft, true)?;
        let _lock = self.lock()?;
        let previous = self.checked(name, expected)?;
        let text = Self::render_entry(
            name,
            draft,
            previous.author,
            previous.created,
            (self.clock)(),
        )?;
        self.save(name, &text)
    }
    pub(crate) fn delete(&self, name: &str, expected: Option<Digest>) -> Result<(), MemoryError> {
        if !valid_name(name) && (expected.is_some() || !safe_stem(name)) {
            return Err(MemoryError::InvalidName);
        }
        let _lock = self.lock()?;
        if let Some(expected) = expected {
            self.checked(name, expected)?;
        }
        fs::remove_file(self.path(name)).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                if valid_name(name) {
                    MemoryError::Missing(name.into())
                } else {
                    MemoryError::InvalidName
                }
            } else {
                e.into()
            }
        })
    }
    fn render_entry(
        name: &str,
        draft: EntryDraft,
        author: Author,
        created: DateTime<FixedOffset>,
        updated: DateTime<FixedOffset>,
    ) -> Result<String, MemoryError> {
        let entry = Entry {
            name: name.into(),
            description: draft.description,
            kind: draft.kind,
            project: draft.project,
            author,
            created,
            updated,
            body: draft.body,
        };
        let text = frontmatter::render(&entry, &entry.body).map_err(io::Error::other)?;
        if text.len() > FILE_LIMIT {
            return Err(MemoryError::FileSize);
        }
        Ok(text)
    }
    fn save(&self, name: &str, text: &str) -> Result<Digest, MemoryError> {
        fs::create_dir_all(self.entries_dir())?;
        atomic_write(
            &self.path(name),
            text.as_bytes(),
            AtomicWritePolicy::NoFollow,
        )
        .map_err(platform_io)?;
        Ok(Sha256::digest(text.as_bytes()).into())
    }
    pub(super) fn entries(&self) -> io::Result<impl Iterator<Item = Entry>> {
        Ok(self.list()?.into_iter().filter_map(|item| match item {
            Listed::Entry { entry, .. } => Some(entry),
            Listed::Broken { .. } => None,
        }))
    }
    pub(crate) fn index(&self, project: Option<&str>) -> io::Result<Option<MemoryIndex>> {
        let mut lines = Vec::new();
        let mut bytes = 0;
        let mut total = 0;
        for entry in self
            .entries()?
            .filter(|e| e.project.is_none() || e.project.as_deref() == project)
        {
            total += 1;
            if total != lines.len() + 1 {
                continue;
            }
            let line = entry.index_line();
            if bytes + line.len() < INDEX_MAX_BYTES {
                bytes += line.len() + 1;
                lines.push(line);
            }
        }
        if lines.is_empty() {
            return Ok(None);
        }
        let mut omitted = total - lines.len();
        let listed = loop {
            if omitted == 0 {
                break lines.len();
            }
            let last =
                format!("{omitted} more entries are not listed; search them with memory_read.");
            if bytes + last.len() < INDEX_MAX_BYTES {
                let listed = lines.len();
                lines.push(last);
                break listed;
            }
            bytes -= lines
                .pop()
                .expect("the omission line fits on its own")
                .len()
                + 1;
            omitted += 1;
        };
        Ok(Some(MemoryIndex {
            lines: lines.join("\n"),
            listed,
            omitted,
        }))
    }
    pub(crate) fn remember(
        &self,
        text: &str,
        project: Option<String>,
    ) -> Result<Remembered, MemoryError> {
        let lock = self.lock()?;
        self.remember_locked(&lock, text, project, (self.clock)(), true)
    }
    pub(super) fn remember_locked(
        &self,
        _lock: &ExclusiveFileLock,
        text: &str,
        project: Option<String>,
        time: DateTime<FixedOffset>,
        limit_body: bool,
    ) -> Result<Remembered, MemoryError> {
        let (base, draft) = note_draft(text, project);
        validate(&base, &draft, limit_body)?;
        let entries = self.list()?;
        let mut first_free = None;
        for suffix in 1..=99 {
            let name = if suffix == 1 {
                base.clone()
            } else {
                format!("{base}-{suffix}")
            };
            match entries
                .iter()
                .find(|e| e.name().eq_ignore_ascii_case(&name))
            {
                Some(Listed::Entry { entry, .. })
                    if entry.body == draft.body && entry.project == draft.project =>
                {
                    return Ok(Remembered::Already {
                        path: self.path(&name),
                        name,
                    });
                }
                None => {
                    first_free.get_or_insert(name);
                }
                _ => {}
            }
        }
        let name = first_free.ok_or_else(|| io::Error::other("too many notes share a name"))?;
        let text = Self::render_entry(&name, draft, Author::Person, time, time)?;
        check_capacity(&entries)?;
        self.save(&name, &text)?;
        Ok(Remembered::Saved {
            path: self.path(&name),
            name,
        })
    }
    /// Entries holding any word of the query, those holding more of them first;
    /// ties keep the most recently updated first.
    pub(crate) fn search(&self, query: &str) -> io::Result<Vec<Entry>> {
        let mut words = Vec::new();
        for word in query.split_whitespace().map(str::to_lowercase) {
            if !words.contains(&word) {
                words.push(word);
            }
        }
        let mut found = Vec::new();
        for entry in self.entries()? {
            let fields = [&entry.name, &entry.description, &entry.body].map(|s| s.to_lowercase());
            let count = words
                .iter()
                .filter(|word| fields.iter().any(|field| field.contains(word.as_str())))
                .count();
            if count > 0 {
                found.push((count, entry));
            }
        }
        found.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
        Ok(found
            .into_iter()
            .take(SEARCH_RESULTS_MAX)
            .map(|(_, entry)| entry)
            .collect())
    }
}
fn check_capacity(entries: &[Listed]) -> Result<(), MemoryError> {
    if entries
        .iter()
        .filter(|e| matches!(e, Listed::Entry { .. }))
        .count()
        >= ENTRY_LIMIT
    {
        Err(MemoryError::Full)
    } else {
        Ok(())
    }
}

fn load(path: &Path, name: &str, include_raw: bool) -> io::Result<Listed> {
    let broken = |reason: &str, raw: String| Listed::Broken {
        name: name.into(),
        reason: reason.into(),
        raw,
    };
    let file = match open_nofollow_nonblocking(path) {
        Ok(file) => file,
        Err(PlatformError::ReparsePointRejected { .. }) => {
            return Ok(broken("not a regular file", String::new()));
        }
        Err(e) => return Err(platform_io(e)),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(broken("not a regular file", String::new()));
    }
    let oversize = meta.len() > FILE_LIMIT as u64;
    let known_reason = if !valid_name(name) {
        Some("the file name is not a valid memory name")
    } else if oversize {
        Some("larger than 64 KiB")
    } else {
        None
    };
    if !include_raw && let Some(reason) = known_reason {
        return Ok(broken(reason, String::new()));
    }
    let mut bytes = Vec::new();
    file.take((FILE_LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    if let Some(reason) =
        known_reason.or_else(|| (bytes.len() > FILE_LIMIT).then_some("larger than 64 KiB"))
    {
        bytes.truncate(FILE_LIMIT);
        return Ok(broken(reason, bounded_text(&bytes)));
    }
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        return Ok(broken("invalid utf-8", bounded_text(&bytes)));
    };
    match parse(name, raw) {
        Ok(entry) => Ok(Listed::Entry {
            entry,
            digest: Sha256::digest(&bytes).into(),
        }),
        Err(reason) => Ok(broken(reason, raw.into())),
    }
}
fn bounded_text(bytes: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    text.truncate(text.floor_char_boundary(FILE_LIMIT));
    text
}
fn parse(name: &str, raw: &str) -> Result<Entry, &'static str> {
    let (yaml, body) = frontmatter::split(raw).map_err(|_| "missing front matter")?;
    // Decode into the typed entry. The YAML parser's diagnostics identify missing
    // fields, enum values and timestamp errors without exposing file contents.
    let mut entry: Entry = frontmatter::parse(yaml).map_err(|e| {
        if e.starts_with("missing field") {
            "missing field"
        } else if e.starts_with("type: unknown variant") {
            "unknown type"
        } else if e.starts_with("author: unknown variant") {
            "unknown author"
        } else if e.starts_with("created:") || e.starts_with("updated:") {
            "invalid timestamp"
        } else {
            "invalid front matter"
        }
    })?;
    if entry.name != name {
        return Err("name does not match the file name");
    }
    if !valid_description(&entry.description) {
        return Err("invalid description");
    }
    entry.body = body
        .strip_suffix("\r\n")
        .or_else(|| body.strip_suffix('\n'))
        .unwrap_or(body)
        .replace("\r\n", "\n");
    Ok(entry)
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{TempDir, tempdir};
    const NOW: &str = "2026-12-16T10:02:00+08:00";
    const LATER: &str = "2026-12-16T11:02:00+08:00";
    const FILE: &str = "---\nname: note\ndescription: 'Note: x'\ntype: feedback\nproject: git-root:repo\nauthor: person\ncreated: 2026-12-16T10:02:00+08:00\nupdated: 2026-12-16T10:02:00+08:00\n---\nfirst\nsecond\n";
    fn clock(store: &mut AgentMemory, time: &'static str) {
        store.set_clock(Arc::new(move || {
            DateTime::parse_from_rfc3339(time).unwrap()
        }));
    }
    fn setup() -> (TempDir, AgentMemory) {
        let root = tempdir().unwrap();
        let mut store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        clock(&mut store, NOW);
        (root, store)
    }
    fn draft() -> EntryDraft {
        EntryDraft {
            description: "Note: x".into(),
            kind: MemoryCategory::Feedback,
            project: Some("git-root:repo".into()),
            body: "first\nsecond".into(),
        }
    }
    fn read_entry(store: &AgentMemory, name: &str) -> (Entry, Digest) {
        let Listed::Entry { entry, digest } = store.read(name).unwrap() else {
            panic!("expected well-formed {name}")
        };
        (entry, digest)
    }
    #[test]
    fn created_bytes_and_read_fields_match_the_digest() {
        let (root, store) = setup();
        assert!(!root.path().join("agents").exists());
        let digest = store.create("note", draft(), Author::Person).unwrap();
        let file = fs::read(store.entries_dir().join("note.md")).unwrap();
        assert_eq!(file, FILE.as_bytes());
        assert_eq!(digest, Digest::from(Sha256::digest(&file)));
        let (entry, seen) = read_entry(&store, "note");
        assert_eq!(seen, digest);
        assert_eq!(
            (
                entry.name.as_str(),
                entry.description.as_str(),
                entry.body.as_str()
            ),
            ("note", "Note: x", "first\nsecond")
        );
        assert_eq!(entry.project.as_deref(), Some("git-root:repo"));
        assert_eq!(
            (entry.kind, entry.author),
            (MemoryCategory::Feedback, Author::Person)
        );
        assert_eq!(entry.created.to_rfc3339(), NOW);
        assert_eq!(entry.updated, entry.created);
        assert!(root.path().join("agents/default/.lock").exists());
        store
            .create(
                "general",
                EntryDraft {
                    project: None,
                    ..draft()
                },
                Author::Agent,
            )
            .unwrap();
        assert!(
            !fs::read_to_string(store.entries_dir().join("general.md"))
                .unwrap()
                .contains("project:")
        );
    }
    fn refuse(name: &str, d: EntryDraft) -> String {
        let (_root, store) = setup();
        store
            .create(name, d, Author::Agent)
            .unwrap_err()
            .to_string()
    }
    #[test]
    fn invalid_names_are_refused() {
        for name in ["", "-abc", "Note", "a_b", "../note", &"x".repeat(65)] {
            assert_eq!(
                refuse(name, draft()),
                "Memory names use lowercase letters, digits and hyphens, start with a letter or digit, and have at most 64 characters."
            );
        }
    }
    #[test]
    fn invalid_descriptions_are_refused() {
        for description in ["", "  ", "x\ny", "x\ry", &"字".repeat(121)] {
            assert_eq!(
                refuse(
                    "note",
                    EntryDraft {
                        description: description.into(),
                        ..draft()
                    }
                ),
                "The description must be one non-empty line of at most 120 characters."
            );
        }
    }

    #[test]
    fn hand_edited_descriptions_are_validated_before_indexing() {
        let (_root, mut store) = setup();
        store.create("healthy", draft(), Author::Person).unwrap();
        clock(&mut store, LATER);
        for (name, description) in [
            ("long", "x".repeat(121)),
            ("multiline", "first line\nsecond line".to_owned()),
            ("huge", "x".repeat(13 * 1024)),
        ] {
            store.create(name, draft(), Author::Person).unwrap();
            let (mut entry, _) = read_entry(&store, name);
            entry.description = description;
            let raw = frontmatter::render(&entry, &entry.body).unwrap();
            fs::write(store.path(name), raw).unwrap();
        }
        let index = store.index(Some("git-root:repo")).unwrap().unwrap();
        assert!(index.lines.contains("- healthy "));
        assert_eq!(index.listed, 1);
        for name in ["long", "multiline", "huge"] {
            assert!(
                matches!(store.read(name).unwrap(), Listed::Broken { reason, .. }
                if reason == "invalid description")
            );
        }
    }
    #[test]
    fn oversized_body_is_refused() {
        assert_eq!(
            refuse(
                "note",
                EntryDraft {
                    body: "字".repeat(1366),
                    ..draft()
                }
            ),
            "The body must be at most 4 KiB."
        );
    }
    #[test]
    fn secrets_are_refused_in_each_field() {
        let msg = "This looks like it contains a secret; memory does not keep secrets.";
        let marker = ["sk", "fixture"].join("-");
        assert_eq!(refuse(&marker, draft()), msg);
        assert_eq!(
            refuse(
                "note",
                EntryDraft {
                    description: marker.clone(),
                    ..draft()
                }
            ),
            msg
        );
        assert_eq!(
            refuse(
                "note",
                EntryDraft {
                    body: marker,
                    ..draft()
                }
            ),
            msg
        );
    }
    #[test]
    fn description_is_checked_before_body() {
        assert_eq!(
            refuse(
                "note",
                EntryDraft {
                    description: String::new(),
                    body: "x".repeat(4097),
                    ..draft()
                }
            ),
            "The description must be one non-empty line of at most 120 characters."
        );
    }
    #[test]
    fn existing_name_is_refused() {
        let (_root, store) = setup();
        store.create("note", draft(), Author::Agent).unwrap();
        assert_eq!(
            store
                .create("note", draft(), Author::Agent)
                .unwrap_err()
                .to_string(),
            "note exists already; read it and update it instead."
        );
    }
    #[test]
    fn missing_entry_is_refused() {
        let (_root, store) = setup();
        let msg = "There is no memory named note.";
        assert_eq!(store.read("note").unwrap_err().to_string(), msg);
        assert_eq!(
            store
                .update("note", draft(), [0; 32])
                .unwrap_err()
                .to_string(),
            msg
        );
        assert_eq!(store.delete("note", None).unwrap_err().to_string(), msg);
    }
    #[test]
    fn update_preserves_authorship_and_detects_a_stale_read() {
        let (_root, mut store) = setup();
        let seen = store.create("note", draft(), Author::Person).unwrap();
        clock(&mut store, LATER);
        let next = store
            .update(
                "note",
                EntryDraft {
                    body: "replacement".into(),
                    ..draft()
                },
                seen,
            )
            .unwrap();
        let (entry, digest) = read_entry(&store, "note");
        assert_eq!(next, digest);
        assert_eq!(entry.author, Author::Person);
        assert_eq!(entry.created.to_rfc3339(), NOW);
        assert_eq!(entry.updated.to_rfc3339(), LATER);
        assert_eq!(entry.body, "replacement");
        assert_eq!(
            store.update("note", draft(), seen).unwrap_err().to_string(),
            "note changed since you last read it, or you have not read it; read it again before changing it."
        );
    }
    #[test]
    fn delete_checks_the_expected_digest() {
        let (_root, store) = setup();
        store.create("note", draft(), Author::Agent).unwrap();
        assert_eq!(
            store.delete("note", Some([0; 32])).unwrap_err().to_string(),
            "note changed since you last read it, or you have not read it; read it again before changing it."
        );
        store.delete("note", None).unwrap();
        assert!(!store.entries_dir().join("note.md").exists());
    }
    #[test]
    fn broken_entries_are_visible_readable_and_person_deletable() {
        let (_root, store) = setup();
        fs::create_dir_all(store.entries_dir()).unwrap();
        let path = store.entries_dir().join("note.md");
        for (raw, reason) in [
            ("old".into(), "missing front matter"),
            (
                FILE.replace("name: note", "name: ["),
                "invalid front matter",
            ),
            (FILE.replace("name: note\n", ""), "missing field"),
            (
                FILE.replace("type: feedback", "type: other"),
                "unknown type",
            ),
            (
                FILE.replace("author: person", "author: other"),
                "unknown author",
            ),
            (FILE.replace(NOW, "someday"), "invalid timestamp"),
            (
                FILE.replace("name: note", "name: other"),
                "name does not match the file name",
            ),
            ("x".repeat(65537), "larger than 64 KiB"),
        ] {
            fs::write(&path, &raw).unwrap();
            assert!(
                matches!(store.list().unwrap().as_slice(),[Listed::Broken{name,reason:why,..}] if name=="note" && why==reason)
            );
            assert!(
                matches!(store.read("note").unwrap(),Listed::Broken{raw:text,reason:why,..} if why==reason && text==raw[..raw.len().min(65536)])
            );
            assert!(store.search("note").unwrap().is_empty());
            assert!(store.index(Some("git-root:repo")).unwrap().is_none());
            let msg = format!(
                "note is malformed ({reason}); the person can fix or delete it in /memory."
            );
            assert_eq!(
                store
                    .update("note", draft(), [0; 32])
                    .unwrap_err()
                    .to_string(),
                msg
            );
            assert_eq!(
                store.delete("note", Some([0; 32])).unwrap_err().to_string(),
                msg
            );
            store.delete("note", None).unwrap();
        }
    }
    #[test]
    fn invalid_stems_reserve_the_name_and_can_be_removed() {
        let (_root, store) = setup();
        fs::create_dir_all(store.entries_dir()).unwrap();
        for name in ["Note.md", ".hidden.md", "other.txt"] {
            fs::write(store.entries_dir().join(name), FILE).unwrap();
        }
        assert!(
            matches!(store.list().unwrap().as_slice(),[Listed::Broken{name,reason,..}] if name=="Note" && reason=="the file name is not a valid memory name")
        );
        assert_eq!(
            store
                .create("note", draft(), Author::Agent)
                .unwrap_err()
                .to_string(),
            "note exists already; read it and update it instead."
        );
        for name in ["../Note", "a\\b", ".hidden", "bad\0name"] {
            assert!(store.delete(name, None).is_err());
        }
        assert!(store.delete("Note", Some([0; 32])).is_err());
        store.delete("Note", None).unwrap();
        assert!(store.list().unwrap().is_empty());
    }
    #[test]
    fn edited_crlf_and_extra_fields_are_accepted() {
        let (_root, store) = setup();
        fs::create_dir_all(store.entries_dir()).unwrap();
        let path = store.entries_dir().join("note.md");
        fs::write(
            &path,
            FILE.replace("author:", "extra: abc\nauthor:")
                .replace('\n', "\r\n"),
        )
        .unwrap();
        let (entry, seen) = read_entry(&store, "note");
        assert_eq!(entry.body, "first\nsecond");
        store.update("note", draft(), seen).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), FILE);
    }
    #[test]
    fn entries_sort_by_updated_then_name_and_broken_last() {
        let (_root, mut store) = setup();
        for name in ["b", "a"] {
            store.create(name, draft(), Author::Agent).unwrap();
        }
        clock(&mut store, LATER);
        store.create("z", draft(), Author::Agent).unwrap();
        for name in ["broken-y", "broken-x"] {
            fs::write(store.entries_dir().join(format!("{name}.md")), "broken").unwrap();
        }
        let names: Vec<_> = store
            .list()
            .unwrap()
            .into_iter()
            .map(|item| match item {
                Listed::Entry { entry, .. } => entry.name,
                Listed::Broken { name, .. } => name,
            })
            .collect();
        assert_eq!(names, ["z", "a", "b", "broken-x", "broken-y"]);
    }
    #[test]
    fn only_well_formed_entries_count_toward_capacity() {
        let (_root, store) = setup();
        fs::create_dir_all(store.entries_dir()).unwrap();
        for i in 0..199 {
            let name = format!("n-{i}");
            fs::write(
                store.entries_dir().join(format!("{name}.md")),
                FILE.replace("name: note", &format!("name: {name}")),
            )
            .unwrap();
        }
        fs::write(store.entries_dir().join("bad.md"), "broken").unwrap();
        store.create("last", draft(), Author::Agent).unwrap();
        assert_eq!(
            store
                .create("another", draft(), Author::Agent)
                .unwrap_err()
                .to_string(),
            "Memory holds 200 entries already; merge or delete some first."
        );
        assert_eq!(
            store
                .create("last", draft(), Author::Agent)
                .unwrap_err()
                .to_string(),
            "last exists already; read it and update it instead."
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn writes_refuse_a_symlink_destination() {
        let (root, store) = setup();
        let digest = store.create("note", draft(), Author::Person).unwrap();
        let path = store.entries_dir().join("note.md");
        let target = root.path().join("original");
        fs::rename(&path, &target).unwrap();
        tokio::fs::symlink(&target, &path).await.unwrap();
        assert!(store.update("note", draft(), digest).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), FILE);
        assert!(path.is_symlink());
    }
    #[test]
    fn index_selects_scopes_marks_authorship_and_orders_by_time() {
        let (_root, mut store) = setup();
        store
            .create(
                "elsewhere",
                EntryDraft {
                    project: Some("other".into()),
                    ..draft()
                },
                Author::Agent,
            )
            .unwrap();
        assert!(store.index(None).unwrap().is_none());
        store
            .create(
                "general",
                EntryDraft {
                    project: None,
                    ..draft()
                },
                Author::Person,
            )
            .unwrap();
        clock(&mut store, LATER);
        store.create("here", draft(), Author::Person).unwrap();
        let index = store.index(Some("git-root:repo")).unwrap().unwrap();
        assert_eq!((index.listed, index.omitted), (2, 0));
        assert_eq!(
            index.lines,
            "- here (feedback, this project, by person): Note: x\n- general (feedback, by person): Note: x"
        );
        assert_eq!(store.index(None).unwrap().unwrap().listed, 1);
    }
    #[test]
    fn omission_line_counts_toward_the_index_budget() {
        let (_root, store) = setup();
        fs::create_dir_all(store.entries_dir()).unwrap();
        let desc = "界".repeat(120);
        for i in 0..140 {
            let name = format!("n-{i:03}");
            fs::write(
                store.path(&name),
                FILE.replace("name: note", &format!("name: {name}"))
                    .replace("'Note: x'", &desc),
            )
            .unwrap();
        }
        let index = store.index(Some("git-root:repo")).unwrap().unwrap();
        assert!(index.omitted > 0);
        assert_eq!(index.listed + index.omitted, 140);
        let prefix = (0..index.listed)
            .map(|i| format!("- n-{i:03} (feedback, this project, by person): {desc}\n"))
            .collect::<String>();
        let suffix = format!(
            "{} more entries are not listed; search them with memory_read.",
            index.omitted
        );
        assert_eq!(index.lines, format!("{prefix}{suffix}"));
        assert!(index.lines.len() < INDEX_MAX_BYTES);
        let next = format!(
            "{prefix}- n-{:03} (feedback, this project, by person): {desc}\n{} more entries are not listed; search them with memory_read.\n",
            index.listed,
            index.omitted - 1
        );
        assert!(next.len() > INDEX_MAX_BYTES);
    }
    #[test]
    fn search_checks_all_scopes_and_fields_with_a_sorted_limit() {
        let (_root, mut store) = setup();
        for i in 0..21 {
            store
                .create(
                    &format!("topic-{i:02}"),
                    EntryDraft {
                        description: "中文 TOPIC".into(),
                        project: Some("other".into()),
                        ..draft()
                    },
                    Author::Agent,
                )
                .unwrap();
        }
        clock(&mut store, LATER);
        store
            .create(
                "newest",
                EntryDraft {
                    description: "elsewhere".into(),
                    body: "ToPiC 详情".into(),
                    project: None,
                    ..draft()
                },
                Author::Person,
            )
            .unwrap();
        fs::write(store.path("topic-broken"), "topic").unwrap();
        let results = store.search("TOPIC").unwrap();
        assert_eq!(results.len(), 20);
        assert_eq!(results[0].name, "newest");
        assert_eq!(results[19].name, "topic-18");
        assert_eq!(store.search("TOPIC-02").unwrap()[0].name, "topic-02");
        assert_eq!(store.search("中文").unwrap().len(), 20);
        assert_eq!(store.search("详情").unwrap()[0].name, "newest");
    }
    fn search_entry(
        store: &mut AgentMemory,
        minute: i64,
        name: &str,
        description: &str,
        body: &str,
    ) {
        let time = DateTime::parse_from_rfc3339(NOW).unwrap() + chrono::Duration::minutes(minute);
        store.set_clock(Arc::new(move || time));
        let draft = EntryDraft {
            description: description.into(),
            body: body.into(),
            ..draft()
        };
        store.create(name, draft, Author::Agent).unwrap();
    }
    fn searched(store: &AgentMemory, query: &str) -> Vec<String> {
        let results = store.search(query).unwrap();
        results.into_iter().map(|entry| entry.name).collect()
    }
    #[test]
    fn search_matches_any_word_and_ranks_by_the_words_found() {
        let (_root, mut store) = setup();
        // One word in each field.
        search_entry(&mut store, 0, "alpha-x", "BETA", "gamma");
        search_entry(&mut store, 1, "two-words", "alpha and beta", "x");
        search_entry(&mut store, 2, "one-word-old", "y", "Alphabet");
        search_entry(&mut store, 3, "no-word", "delta", "epsilon");
        search_entry(&mut store, 4, "one-word-new", "z", "a GaMmA ray");
        assert_eq!(
            searched(&store, "Alpha beta GAMMA"),
            ["alpha-x", "two-words", "one-word-new", "one-word-old"]
        );
    }
    #[test]
    fn search_finds_an_entry_holding_every_word_apart() {
        let (_root, mut store) = setup();
        search_entry(
            &mut store,
            0,
            "timing-tests",
            "计时断言测试：先重跑",
            "不要放宽 50 ms 阈值；耗时由产品定。",
        );
        search_entry(&mut store, 1, "flaky-ci", "CI 不稳时先重跑", "x");
        search_entry(&mut store, 2, "release", "Release after CI", "y");
        search_entry(&mut store, 3, "test-words", "测试", "z");
        assert_eq!(
            searched(&store, "测试 重跑 耗时 断言 阈值"),
            ["timing-tests", "test-words", "flaky-ci"]
        );
        search_entry(&mut store, 4, "release-test", "先测试再发布", "w");
        assert_eq!(searched(&store, "发布 测试")[0], "release-test");
        // Without a space, Chinese words are one string.
        assert!(searched(&store, "发布测试").is_empty());
    }
    #[test]
    fn search_drops_repeated_words_and_extra_whitespace() {
        let (_root, mut store) = setup();
        search_entry(&mut store, 0, "only-alpha", "alpha", "x");
        search_entry(&mut store, 1, "only-beta", "beta", "y");
        // Counting alpha three times would put the older entry first.
        assert_eq!(
            searched(&store, "  alpha\u{3000}ALPHA\t\nAlpha  beta "),
            ["only-beta", "only-alpha"]
        );
        assert_eq!(searched(&store, " beta\n"), ["only-beta"]);
        assert!(searched(&store, " \t\u{3000}").is_empty());
    }
    #[test]
    fn search_ranks_before_it_keeps_twenty() {
        let (_root, mut store) = setup();
        search_entry(&mut store, 0, "both", "alpha", "beta");
        for minute in 1..=22 {
            let name = format!("alpha-{minute:02}");
            search_entry(&mut store, minute, &name, "alpha", "x");
        }
        let mut expected = vec!["both".to_string()];
        expected.extend((4..=22).rev().map(|minute| format!("alpha-{minute:02}")));
        assert_eq!(searched(&store, "alpha beta"), expected);
        assert_eq!(searched(&store, "alpha").len(), SEARCH_RESULTS_MAX);
        assert_eq!(searched(&store, "alpha")[0], "alpha-22");
    }
    #[test]
    fn remember_trims_and_deduplicates_the_whole_body() {
        let (_root, store) = setup();
        let text = "Alpha  \nBeta";
        let expected = format!("note-{}", &super::super::sha256_hex(text.as_bytes())[..8]);
        let saved = store.remember(&format!("\n  {text}\n"), None).unwrap();
        assert!(
            matches!(saved,Remembered::Saved{name,path} if name==expected && path==store.path(&expected))
        );
        let (entry, digest) = read_entry(&store, &expected);
        assert_eq!(entry.body, text);
        assert_eq!(entry.description, "Alpha");
        assert_eq!(entry.kind, MemoryCategory::User);
        assert_eq!(entry.author, Author::Person);
        assert_eq!(entry.project, None);
        assert!(
            matches!(store.remember(text,None).unwrap(),Remembered::Already{name,path} if name==expected && path==store.path(&expected))
        );
        assert_eq!(read_entry(&store, &expected).1, digest);
    }

    #[test]
    fn remember_deduplicates_lf_and_crlf_in_both_orders() {
        let lf = "Alpha\nBeta";
        let crlf = "Alpha\r\nBeta";
        for (first, second) in [(crlf, lf), (lf, crlf)] {
            let (_root, store) = setup();
            let Remembered::Saved { name, path } = store.remember(first, None).unwrap() else {
                panic!("expected the first note to be saved");
            };
            let repeated = store.remember(second, None).unwrap();
            assert!(
                matches!(&repeated, Remembered::Already { name: found, path: found_path }
                    if found == &name && found_path == &path),
                "remembering {second:?} after {first:?} returned {repeated:?}"
            );
            assert_eq!(store.list().unwrap().len(), 1);
            assert_eq!(read_entry(&store, &name).0.body, lf);
        }
    }

    #[test]
    fn remember_finds_the_matching_scope_and_suffix() {
        let (_root, store) = setup();
        let text = "Same decision";
        let a = || Some("git-root:a".into());
        let b = || Some("git-root:b".into());
        let Remembered::Saved { name: base, .. } = store.remember(text, a()).unwrap() else {
            panic!("first project must get its own note");
        };
        let Remembered::Saved { name: suffix, path } = store.remember(text, b()).unwrap() else {
            panic!("second project must get its own note");
        };
        assert_eq!(suffix, format!("{base}-2"));
        let index = store.index(Some("git-root:b")).unwrap().unwrap();
        assert_eq!(index.listed, 1);
        assert!(index.lines.starts_with(&format!("- {suffix} ")));
        assert!(
            matches!(store.remember(text, b()).unwrap(), Remembered::Already { name, path: found }
            if name == suffix && found == path)
        );
    }

    #[test]
    fn remember_finds_an_existing_suffix_after_the_base_is_deleted() {
        let (_root, store) = setup();
        let text = "Same decision";
        let base = format!("note-{}", &super::super::sha256_hex(text.as_bytes())[..8]);
        store.create(&base, draft(), Author::Person).unwrap();
        let Remembered::Saved { name, path } = store.remember(text, None).unwrap() else {
            panic!("the occupied base should force a suffix");
        };
        assert_eq!(name, format!("{base}-2"));
        store.delete(&base, None).unwrap();
        assert!(
            matches!(store.remember(text, None).unwrap(), Remembered::Already { name: found, path: found_path }
            if found == name && found_path == path)
        );
        assert!(!store.path(&base).exists());
    }
    #[test]
    fn colliding_note_gets_a_suffix_and_unicode_project_description() {
        let (_root, store) = setup();
        let text = format!("{}\nrest", "界".repeat(123));
        let base = format!("note-{}", &super::super::sha256_hex(text.as_bytes())[..8]);
        store.create(&base, draft(), Author::Agent).unwrap();
        let note = store.remember(&text, Some("repo".into())).unwrap();
        let Remembered::Saved { name, .. } = note else {
            panic!("new note")
        };
        assert_eq!(name, format!("{base}-2"));
        let (entry, _) = read_entry(&store, &name);
        assert_eq!(entry.description, "界".repeat(120));
        assert_eq!(entry.project.as_deref(), Some("repo"));
        assert_eq!(entry.kind, MemoryCategory::Project);
        assert_eq!(entry.body, text);
    }
}
