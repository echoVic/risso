//! Import progress and entries are published under the same agent lock. A failed
//! source keeps its previous checkpoint so a later load can retry it safely.
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use orca_platform::PlatformError;
use orca_platform::fs::{AtomicWritePolicy, ExclusiveFileLock, atomic_write};
use serde::{Deserialize, Serialize};

use super::agent::{AgentMemory, ImportFailure, MemoryError};
use super::sha256_hex;

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    schema_version: u32,
    imports: BTreeMap<String, Progress>,
    #[serde(default)]
    skipped: Vec<SkippedItem>,
}
#[derive(Deserialize, Serialize, PartialEq)]
struct Progress {
    bytes: usize,
    sha256: String,
}

#[derive(Deserialize, Serialize)]
struct SkippedItem {
    source: String,
    sha256: String,
    reason: String,
}

/// Builds the path of a checkpoint key, which always uses '/', one component at
/// a time so it displays with the platform's separators.
fn under_root(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

impl Checkpoint {
    fn read(path: &Path) -> Result<Self, ImportFailure> {
        let unreadable = || ImportFailure {
            source: path.into(),
            reason: "agent.json is not readable".into(),
            item: false,
        };
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
                return Ok(Self {
                    schema_version: 1,
                    imports: BTreeMap::new(),
                    skipped: Vec::new(),
                });
            }
            Err(_) => return Err(unreadable()),
        };
        let checkpoint: Self = serde_json::from_slice(&data).map_err(|_| unreadable())?;
        if checkpoint.schema_version != 1 {
            return Err(unreadable());
        }
        Ok(checkpoint)
    }

    fn prune_missing_skips(&mut self, root: &Path) -> bool {
        let before = self.skipped.len();
        self.skipped.retain(|skip| {
            if let Err(e) = fs::symlink_metadata(under_root(root, &skip.source))
                && e.kind() == io::ErrorKind::NotFound
            {
                // If the file returns, even identical bytes need their skips rebuilt.
                self.imports.remove(&skip.source);
                return false;
            }
            true
        });
        self.skipped.len() != before
    }
}
impl AgentMemory {
    pub(crate) fn import_legacy(&self) -> Vec<ImportFailure> {
        self.import_legacy_with_lock(ExclusiveFileLock::acquire)
    }

    pub(super) fn import_legacy_for_prompt(&self) -> Vec<ImportFailure> {
        self.import_legacy_with_lock(ExclusiveFileLock::try_acquire)
    }

    fn import_legacy_with_lock(
        &self,
        acquire: impl FnOnce(&Path) -> Result<ExclusiveFileLock, PlatformError>,
    ) -> Vec<ImportFailure> {
        let state = self.directory().join("agent.json");
        let user = self.root.join("user.md");
        let projects = self.root.join("projects");
        if !needs_import(&state, &user, &projects) {
            return Vec::new();
        }

        let lock_path = self.directory().join(".lock");
        let lock = match acquire(&lock_path) {
            Ok(lock) => lock,
            Err(PlatformError::LockContended { .. }) => return Vec::new(),
            Err(e) => return vec![failure(&lock_path, io::Error::other(e))],
        };
        let mut checkpoint = match Checkpoint::read(&state) {
            Ok(c) => c,
            Err(e) => return vec![e],
        };
        let mut failures = Vec::new();
        let mut changed = false;
        let mut import = |source: &Path, project: Option<&Path>| match self.import_source(
            &lock,
            source,
            project,
            &mut checkpoint,
        ) {
            Ok(wrote) => changed |= wrote,
            Err(e) => failures.push(failure(source, e)),
        };
        import(&user, None);
        let directory_errors =
            for_project_sources(&projects, |source, project| import(source, Some(project)));
        failures.extend(directory_errors);
        changed |= checkpoint.prune_missing_skips(&self.root);
        if changed {
            let result = serde_json::to_vec(&checkpoint)
                .map_err(io::Error::other)
                .and_then(|bytes| {
                    atomic_write(&state, &bytes, AtomicWritePolicy::NoFollow)
                        .map_err(io::Error::other)
                });
            if let Err(e) = result {
                failures.push(failure(&state, e));
            }
        }
        failures.extend(checkpoint.skipped.into_iter().map(|skipped| ImportFailure {
            source: under_root(&self.root, &skipped.source),
            reason: skipped.reason,
            item: true,
        }));
        failures
    }
    fn import_source(
        &self,
        lock: &ExclusiveFileLock,
        source: &Path,
        project_dir: Option<&Path>,
        checkpoint: &mut Checkpoint,
    ) -> io::Result<bool> {
        let mut file = match fs::File::open(source) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound && !source.is_symlink() => {
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        let project = project_dir.map(import_identity).transpose()?;
        // The source and root are constructed together. JSON paths always use '/',
        // including when the previous import was performed on Windows.
        let relative = source
            .strip_prefix(&self.root)
            .expect("source under memory root")
            .iter()
            .map(|part| {
                part.to_str()
                    .ok_or_else(|| io::Error::other("invalid utf-8"))
            })
            .collect::<io::Result<Vec<_>>>()?
            .join("/");
        let modified = DateTime::<Local>::from(file.metadata()?.modified()?).fixed_offset();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let previous = checkpoint.imports.get(&relative);
        let matched = previous.filter(|p| {
            bytes
                .get(..p.bytes)
                .is_some_and(|prefix| sha256_hex(prefix) == p.sha256)
        });
        if matched.is_some_and(|p| p.bytes == bytes.len()) {
            return Ok(false);
        }
        let start = matched.map_or(0, |p| p.bytes);
        let text = std::str::from_utf8(&bytes[start..]).map_err(io::Error::other)?;
        // Stage skips until the entire source succeeds, just like its byte checkpoint.
        let mut skipped = Vec::new();
        let mut lines = Vec::new();
        let mut save = |lines: &mut Vec<&str>| -> io::Result<()> {
            let item = lines.join("\n");
            lines.clear();
            let text = item.trim();
            if text.is_empty() {
                return Ok(());
            }
            match self.remember_locked(lock, text, project.clone(), modified, false) {
                Ok(_) => Ok(()),
                Err(
                    error @ (MemoryError::Secret
                    | MemoryError::Description
                    | MemoryError::Body
                    | MemoryError::FileSize
                    | MemoryError::InvalidName),
                ) => {
                    skipped.push(SkippedItem {
                        source: relative.clone(),
                        sha256: sha256_hex(text.as_bytes()),
                        reason: error.to_string(),
                    });
                    Ok(())
                }
                Err(error) => Err(io::Error::other(error)),
            }
        };
        for line in text.lines() {
            if let Some(first) = line.strip_prefix("- ") {
                save(&mut lines)?;
                lines.push(first);
            } else {
                lines.push(line);
            }
        }
        save(&mut lines)?;
        if start == 0 {
            checkpoint.skipped.retain(|s| s.source != relative);
        }
        for skip in skipped {
            if !checkpoint
                .skipped
                .iter()
                .any(|s| s.source == relative && s.sha256 == skip.sha256)
            {
                checkpoint.skipped.push(skip);
            }
        }
        checkpoint.imports.insert(
            relative,
            Progress {
                bytes: bytes.len(),
                sha256: sha256_hex(&bytes),
            },
        );
        Ok(true)
    }
}

fn needs_import(state: &Path, user: &Path, projects: &Path) -> bool {
    if !is_missing(state) || !is_missing(user) {
        return true;
    }
    let mut has_source = false;
    let errors = for_project_sources(projects, |source, _| {
        has_source = has_source || !is_missing(source);
    });
    has_source || !errors.is_empty()
}

fn is_missing(path: &Path) -> bool {
    // A dangling link or any error other than absence needs normal import handling.
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

fn import_identity(dir: &Path) -> io::Result<String> {
    #[derive(Deserialize)]
    struct Metadata {
        project_identity: String,
    }
    let data = fs::read(dir.join("project.json"))?;
    let meta: Metadata = serde_json::from_slice(&data)
        .map_err(|_| io::Error::other("invalid project memory metadata"))?;
    if meta.project_identity.trim().is_empty() {
        return Err(io::Error::other("invalid project memory metadata"));
    }
    Ok(meta.project_identity)
}
fn for_project_sources(path: &Path, mut visit: impl FnMut(&Path, &Path)) -> Vec<ImportFailure> {
    let dirs = match fs::read_dir(path) {
        Ok(dirs) => dirs,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => return vec![failure(path, e)],
    };
    let mut errors = Vec::new();
    let mut projects = Vec::new();
    for entry in dirs {
        match entry.and_then(|e| Ok((e.file_type()?, e.path()))) {
            Ok((kind, dir)) if kind.is_dir() => projects.push(dir),
            Ok(_) => {}
            Err(e) => errors.push(failure(path, e)),
        }
    }
    projects.sort();
    for dir in projects {
        visit(&dir.join("memory.md"), &dir);
    }
    errors
}
fn failure(source: &Path, error: io::Error) -> ImportFailure {
    ImportFailure {
        source: source.into(),
        reason: error.to_string(),
        item: false,
    }
}

#[cfg(test)]
mod import_tests {
    use super::super::agent::{Author, DEFAULT_AGENT, Entry, Listed, MemoryCategory};
    use super::*;
    use std::io::Write;
    use std::time::{Duration, UNIX_EPOCH};
    use tempfile::tempdir;

    fn legacy(root: &Path, relative: &str, content: &str) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }
    fn note(store: &AgentMemory, text: &str) -> Entry {
        let name = format!("note-{}", &super::super::sha256_hex(text.as_bytes())[..8]);
        let Listed::Entry { entry, .. } = store.read(&name).unwrap() else {
            panic!("expected {name}")
        };
        entry
    }
    fn state(store: &AgentMemory) -> PathBuf {
        store.entries_dir().parent().unwrap().join("agent.json")
    }
    fn mtime(path: &Path) -> std::time::SystemTime {
        fs::metadata(path).unwrap().modified().unwrap()
    }

    #[test]
    fn import_legacy_without_sources_leaves_missing_root_absent() {
        let home = tempdir().unwrap();
        let root = home.path().join("memory");
        let store = AgentMemory::open(&root, DEFAULT_AGENT);

        assert!(store.import_legacy().is_empty());
        assert!(matches!(
            fs::symlink_metadata(&root),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn import_legacy_without_sources_leaves_empty_root_empty() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);

        assert!(store.import_legacy().is_empty());
        assert!(fs::read_dir(root.path()).unwrap().next().is_none());
    }

    #[test]
    #[cfg(unix)]
    fn import_legacy_reports_dangling_links() {
        for relative in [
            "agents/default/agent.json",
            "user.md",
            "projects/one/memory.md",
        ] {
            let root = tempdir().unwrap();
            let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
            let path = root.path().join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(root.path().join("missing"), &path).unwrap();

            let failures = store.import_legacy();
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0].source, path);
            assert!(!failures[0].item);
        }
    }

    #[test]
    fn imports_items_projects_and_source_times_without_changing_legacy_files() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let user = "before\nfirst\n- Alpha\nBeta\n- \n  \n- Last\n";
        let user_path = legacy(root.path(), "user.md", user);
        let when = UNIX_EPOCH + Duration::from_secs(1700000000);
        fs::File::options()
            .write(true)
            .open(&user_path)
            .unwrap()
            .set_modified(when)
            .unwrap();
        let mut sources = vec![(user_path, user.to_string())];
        for project in ["one", "two"] {
            let metadata = format!(r#"{{"project_identity":"git-root:{project}"}}"#);
            let content = format!("- Project {project}\n");
            for (file, text) in [("project.json", metadata), ("memory.md", content)] {
                sources.push((
                    legacy(root.path(), &format!("projects/{project}/{file}"), &text),
                    text,
                ));
            }
        }
        assert!(store.import_legacy().is_empty());
        assert_eq!(store.list().unwrap().len(), 5);
        for body in ["before\nfirst", "Alpha\nBeta", "Last"] {
            let e = note(&store, body);
            assert_eq!(e.body, body);
            assert_eq!(e.description, body.lines().next().unwrap());
            assert_eq!(e.author, Author::Person);
            assert_eq!(e.kind, MemoryCategory::User);
            assert_eq!(e.created, DateTime::<Local>::from(when).fixed_offset());
            assert_eq!(e.updated, e.created);
        }
        for p in ["one", "two"] {
            let e = note(&store, &format!("Project {p}"));
            assert_eq!(e.project, Some(format!("git-root:{p}")));
            assert_eq!(e.kind, MemoryCategory::Project);
        }
        for (path, original) in &sources {
            assert_eq!(fs::read(path).unwrap(), original.as_bytes());
        }
        let record: serde_json::Value =
            serde_json::from_slice(&fs::read(state(&store)).unwrap()).unwrap();
        assert_eq!(record["schema_version"], 1);
        assert_eq!(
            record["imports"]["user.md"],
            serde_json::json!({"bytes":user.len(),"sha256":super::super::sha256_hex(user.as_bytes())})
        );
        assert!(record["imports"].get("projects/one/memory.md").is_some());
        let checkpoint = state(&store);
        fs::File::options()
            .write(true)
            .open(&checkpoint)
            .unwrap()
            .set_modified(when)
            .unwrap();
        let entry = store
            .entries_dir()
            .join(format!("{}.md", note(&store, "Last").name));
        fs::File::options()
            .write(true)
            .open(&entry)
            .unwrap()
            .set_modified(when)
            .unwrap();
        let other = AgentMemory::open(root.path(), DEFAULT_AGENT);
        assert!(other.import_legacy().is_empty());
        assert_eq!(mtime(&checkpoint), when);
        assert_eq!(mtime(&entry), when);
        assert_eq!(other.list().unwrap().len(), 5);
        assert!(checkpoint.with_file_name(".lock").is_file());
    }

    #[test]
    fn imports_the_same_note_in_two_project_scopes() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let mut projects = Vec::new();
        for name in ["one", "two"] {
            let project = format!("git-root:{name}");
            legacy(
                root.path(),
                &format!("projects/{name}/project.json"),
                &serde_json::json!({"project_identity": project}).to_string(),
            );
            legacy(
                root.path(),
                &format!("projects/{name}/memory.md"),
                "- Shared decision\n",
            );
            projects.push(project);
        }
        assert!(store.import_legacy().is_empty());
        assert_eq!(store.list().unwrap().len(), 2);
        for project in projects {
            let index = store.index(Some(&project)).unwrap().unwrap();
            assert_eq!(index.listed, 1);
            assert!(index.lines.contains("Shared decision"));
        }
    }
    #[test]
    fn append_imports_only_the_tail_and_changed_prefix_reimports_whole_file() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let path = legacy(root.path(), "user.md", "- old\n- kept\n");
        assert!(store.import_legacy().is_empty());
        let old = note(&store, "old").name;
        store.delete(&old, None).unwrap();
        let other = AgentMemory::open(root.path(), DEFAULT_AGENT);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"- appended\n")
            .unwrap();
        assert!(other.import_legacy().is_empty());
        assert!(other.read(&old).is_err());
        assert_eq!(note(&other, "appended").body, "appended");
        fs::write(&path, "- old\n- kept\n- rewritten at length\n").unwrap();
        assert!(store.import_legacy().is_empty());
        assert_eq!(store.list().unwrap().len(), 4);
        assert_eq!(note(&store, "old").name, old);
        fs::write(&path, "- tiny").unwrap();
        assert!(other.import_legacy().is_empty());
        assert_eq!(other.list().unwrap().len(), 5);
    }
    #[test]
    fn project_metadata_failures_are_local_and_retryable() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        legacy(root.path(), "user.md", "- general");
        let source = legacy(root.path(), "projects/one/memory.md", "- scoped");
        legacy(root.path(), "projects/empty/project.json", "{");
        for invalid in [None, Some("{"), Some("{}")] {
            if let Some(content) = invalid {
                legacy(root.path(), "projects/one/project.json", content);
            }
            let failures = store.import_legacy();
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0].source, source);
            assert!(!failures[0].reason.is_empty());
            assert!(!failures[0].item);
            assert_eq!(store.list().unwrap().len(), 1);
        }
        legacy(
            root.path(),
            "projects/one/project.json",
            r#"{"project_identity":"repo"}"#,
        );
        assert!(store.import_legacy().is_empty());
        assert_eq!(note(&store, "scoped").project.as_deref(), Some("repo"));
    }
    #[test]
    fn unreadable_or_unknown_checkpoint_stops_all_importing() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        legacy(root.path(), "user.md", "- untouched");
        for bad in ["{", r#"{"schema_version":2,"imports":{}}"#] {
            let p = legacy(root.path(), "agents/default/agent.json", bad);
            let failures = store.import_legacy();
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0].source, p);
            assert_eq!(failures[0].reason, "agent.json is not readable");
            assert!(!failures[0].item);
            assert_eq!(fs::read_to_string(p).unwrap(), bad);
            assert!(store.list().unwrap().is_empty());
        }
    }
    #[test]
    fn oversized_legacy_note_is_skipped_when_memory_is_full() {
        use super::super::agent::Remembered;

        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let existing = "Already in memory";
        store.remember(existing, None).unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-16T12:00:00+00:00").unwrap();
        for i in 1..200 {
            let name = format!("entry-{i}");
            let entry = Entry {
                name: name.clone(),
                description: "Existing entry".into(),
                kind: MemoryCategory::User,
                project: None,
                author: Author::Person,
                created: now,
                updated: now,
                body: "An existing note".into(),
            };
            let text = orca_core::frontmatter::render(&entry, &entry.body).unwrap();
            fs::write(store.entries_dir().join(format!("{name}.md")), text).unwrap();
        }
        assert_eq!(store.entries().unwrap().count(), 200);
        assert!(matches!(
            store.remember(existing, None).unwrap(),
            Remembered::Already { .. }
        ));
        assert!(matches!(
            store.remember("A new note that fits", None),
            Err(MemoryError::Full)
        ));

        let body = "x".repeat(64 * 1024 - 1);
        let source = legacy(root.path(), "user.md", &format!("- {existing}\n- {body}\n"));
        for _ in 0..2 {
            let failures = store.import_legacy();
            let [skip] = failures.as_slice() else {
                panic!("expected an item skip: {failures:?}");
            };
            assert!(skip.item, "{skip:?}");
            assert_eq!(skip.source, source);
            assert_eq!(skip.reason, "too large for one entry (over 64 KiB)");
            assert_eq!(store.entries().unwrap().count(), 200);
        }
        let checkpoint = Checkpoint::read(&state(&store)).unwrap();
        assert!(checkpoint.imports.contains_key("user.md"));
        assert_eq!(checkpoint.skipped.len(), 1);
    }

    #[test]
    fn import_allows_a_body_over_four_kib_and_retries_a_partial_source() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let long = "x".repeat(5000);
        let path = legacy(root.path(), "user.md", &format!("- {long}\n"));
        assert!(store.import_legacy().is_empty());
        let checkpoint = fs::read(state(&store)).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"- \xff\n")
            .unwrap();
        let failures = store.import_legacy();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].source, path);
        assert!(!failures[0].item);
        assert_eq!(fs::read(state(&store)).unwrap(), checkpoint);
        assert_eq!(note(&store, &long).body, long);
        fs::write(path, format!("- {long}\n- fixed\n")).unwrap();
        assert!(store.import_legacy().is_empty());
        assert_eq!(store.list().unwrap().len(), 2);
    }

    #[test]
    fn skipped_item_is_reported_across_reloads_and_whole_file_reimports() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let rejected = ["sk", "fixture"].join("-");
        let original = format!("- first\n-  {rejected}  \n- last\n");
        let source = legacy(root.path(), "user.md", &original);
        legacy(
            root.path(),
            "agents/default/agent.json",
            r#"{"schema_version":1,"imports":{}}"#,
        );

        let reason = "This looks like it contains a secret; memory does not keep secrets.";
        let check = |store: &AgentMemory, contents: &str| {
            let failures = store.import_legacy();
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0].source, source);
            assert_eq!(failures[0].reason, reason);
            assert!(failures[0].item);
            let checkpoint = fs::read(state(store)).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&checkpoint).unwrap(),
                serde_json::json!({
                    "schema_version": 1,
                    "imports": {"user.md": {"bytes": contents.len(), "sha256": sha256_hex(contents.as_bytes())}},
                    "skipped": [{"source": "user.md", "sha256": sha256_hex(rejected.as_bytes()), "reason": reason}]
                })
            );
        };
        check(&store, &original);
        assert_eq!(store.list().unwrap().len(), 2);
        let mut files = vec![state(&store)];
        for text in ["first", "last"] {
            let entry = note(&store, text);
            assert_eq!(entry.body, text);
            files.push(store.entries_dir().join(format!("{}.md", entry.name)));
        }
        let when = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for file in &files {
            fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        let reopened = AgentMemory::open(root.path(), DEFAULT_AGENT);
        check(&reopened, &original);
        for file in files {
            assert_eq!(mtime(&file), when);
        }

        let edited = original.replace("first", "edited");
        fs::write(&source, &edited).unwrap();
        check(&reopened, &edited);
        assert_eq!(note(&reopened, "edited").body, "edited");
    }

    #[test]
    fn identical_skipped_text_is_recorded_separately_for_each_source() {
        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let text = format!("- {}\n", ["sk", "fixture"].join("-"));
        let user = legacy(root.path(), "user.md", &text);
        let project = legacy(root.path(), "projects/one/memory.md", &text);
        legacy(
            root.path(),
            "projects/one/project.json",
            r#"{"project_identity":"repo"}"#,
        );
        assert_eq!(store.import_legacy().len(), 2);
        let mut sources: Vec<_> = store
            .import_legacy()
            .into_iter()
            .map(|f| f.source)
            .collect();
        sources.sort();
        assert_eq!(sources, [project.clone(), user.clone()]);
        let native = root.path().join("projects").join("one").join("memory.md");
        assert!(
            sources
                .iter()
                .any(|source| source.as_os_str() == native.as_os_str()),
            "skipped project note should display with native separators: {sources:?}"
        );

        fs::remove_dir_all(project.parent().unwrap()).unwrap();
        let failures = store.import_legacy();
        assert_eq!(failures.len(), 1);
        assert!(failures[0].item);
        assert_eq!(failures[0].source, user);
        let checkpoint = Checkpoint::read(&state(&store)).unwrap();
        assert_eq!(checkpoint.skipped.len(), 1);
        assert_eq!(checkpoint.skipped[0].source, "user.md");

        fs::remove_file(&user).unwrap();
        assert!(store.import_legacy().is_empty());
        assert!(Checkpoint::read(&state(&store)).unwrap().skipped.is_empty());

        fs::write(user, text).unwrap();
        assert!(matches!(&store.import_legacy()[..], [failure] if failure.item));
    }

    #[test]
    fn a_github_token_in_prose_is_refused_and_skipped() {
        use super::super::agent::EntryDraft;

        let root = tempdir().unwrap();
        let store = AgentMemory::open(root.path(), DEFAULT_AGENT);
        let line = format!("部署机器的 token 是 ghp_{}", "Xy9".repeat(12));
        let draft = EntryDraft {
            description: "Deploy machine".into(),
            kind: MemoryCategory::User,
            project: None,
            body: line.clone(),
        };
        assert!(matches!(
            store.create("deploy-machine", draft, Author::Agent),
            Err(MemoryError::Secret)
        ));

        let source = legacy(
            root.path(),
            "user.md",
            &format!("- {line}\n- 部署机器在上海\n"),
        );
        let failures = store.import_legacy();
        let [skip] = failures.as_slice() else {
            panic!("expected one skipped note: {failures:?}");
        };
        assert!(skip.item);
        assert_eq!(skip.source, source);
        assert_eq!(skip.reason, MemoryError::Secret.to_string());
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(note(&store, "部署机器在上海").body, "部署机器在上海");
    }

    fn import_with_skipped_note(root: &Path) -> (AgentMemory, PathBuf) {
        let store = AgentMemory::open(root, DEFAULT_AGENT);
        let source = legacy(
            root,
            "user.md",
            &format!("- {}\n", ["sk", "fixture"].join("-")),
        );
        assert!(matches!(&store.import_legacy()[..], [failure] if failure.item));
        (store, source)
    }

    #[test]
    fn replacing_a_skipped_note_clears_its_record() {
        let root = tempdir().unwrap();
        let (store, source) = import_with_skipped_note(root.path());
        fs::write(source, "- corrected\n").unwrap();
        assert!(store.import_legacy().is_empty());
        assert!(Checkpoint::read(&state(&store)).unwrap().skipped.is_empty());
        assert_eq!(note(&store, "corrected").body, "corrected");
    }

    #[test]
    fn appending_a_note_keeps_an_earlier_skip_and_imports_the_tail() {
        let root = tempdir().unwrap();
        let (store, source) = import_with_skipped_note(root.path());
        let before = Checkpoint::read(&state(&store)).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(source)
            .unwrap()
            .write_all(b"- appended\n")
            .unwrap();
        assert!(matches!(&store.import_legacy()[..], [failure] if failure.item));
        let after = Checkpoint::read(&state(&store)).unwrap();
        assert_eq!(after.skipped.len(), 1);
        assert_eq!(after.skipped[0].sha256, before.skipped[0].sha256);
        assert_eq!(note(&store, "appended").body, "appended");
    }

    #[test]
    fn invalid_utf8_during_reimport_preserves_the_previous_skip() {
        let root = tempdir().unwrap();
        let (store, source) = import_with_skipped_note(root.path());
        let before = fs::read(state(&store)).unwrap();
        fs::write(&source, [0xff]).unwrap();
        let failures = store.import_legacy();
        assert_eq!(failures.len(), 2);
        assert!(failures.iter().all(|f| f.source == source));
        assert!(failures.iter().any(|f| !f.item));
        assert!(failures.iter().any(|f| f.item));
        assert_eq!(fs::read(state(&store)).unwrap(), before);
    }
}
