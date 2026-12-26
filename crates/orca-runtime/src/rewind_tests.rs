//! `/rewind` runtime contract: durable `session.snapshot` / `session.rewind`
//! records, the effective-history readers, the checkpoint list projection and
//! the file restore round trip.
//!
//! These tests deliberately use the transcript writer and the rewind readers
//! plus `orca-rewind`'s store and planner, so they exercise the same durable
//! representation the runtime capture and coordinator produce. They live
//! inside the crate because the thread-store rewind readers are `pub(crate)`.

use std::path::{Path, PathBuf};

use crate::history::{SessionWriter, TestOrcaHomeGuard, load_session, redirect_test_orca_home};
use crate::session::InteractiveSession;
use crate::thread_store::{
    BlobRef, ConversationRewindRecord, FileSnapshotRecord, SessionRewindRecord,
    SnapshotChangeStats, SnapshotFileEntry, read_effective_user_messages, read_snapshot_retention,
    read_snapshots, read_transcript_before_message,
};
use orca_core::approval_types::ActionKind;
use orca_core::conversation::{Conversation, Message};
use orca_core::rewind::RewindMode;
use orca_core::thread_identity::TurnId;
use orca_core::tool_types::{ToolName, ToolRequest};
use orca_rewind::{
    Applier, PlanOptions, PreImage, RewindStore, SnapshotFileView, SnapshotView, build_plan,
    file_sha256,
};
use tempfile::TempDir;

pub(crate) struct Fixture {
    _home_guard: TestOrcaHomeGuard,
    home: TempDir,
    cwd: TempDir,
    pub(crate) writer: SessionWriter,
    session_id: String,
    transcript: PathBuf,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let home = tempfile::tempdir().expect("temporary ORCA_HOME");
        let home_guard = redirect_test_orca_home(home.path());
        let cwd = tempfile::tempdir().expect("workspace");
        let writer = SessionWriter::start(
            cwd.path(),
            "mock",
            Some("mock-model".to_string()),
            "rewind contract",
        )
        .expect("writer");
        let transcript = load_session("latest").expect("transcript");
        let transcript_path = transcript.path.clone();
        let session_id = transcript.meta.session_id.clone();
        Self {
            _home_guard: home_guard,
            home,
            cwd,
            writer,
            session_id,
            transcript: transcript_path,
        }
    }

    pub(crate) fn cwd(&self) -> &Path {
        self.cwd.path()
    }

    pub(crate) fn append_turn(&mut self, prompt: &str, reply: &str) {
        self.append_typed_turn(prompt, None, reply);
    }

    /// A turn whose prompt is saved with `typed`, what of it a person typed.
    pub(crate) fn append_typed_turn(
        &mut self,
        prompt: &str,
        typed: Option<orca_core::conversation::TypedParts>,
        reply: &str,
    ) {
        self.writer.enter_turn(TurnId::new());
        self.writer
            .append_message(&Message::user(prompt.to_string()).with_typed_parts(typed))
            .expect("user message");
        self.writer
            .append_message(&Message::Assistant {
                cut_short: None,
                content: Some(reply.to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
            })
            .expect("assistant message");
    }

    /// A turn whose prompt is saved as given by `origin`.
    fn append_turn_from(
        &mut self,
        origin: orca_core::conversation::UserOrigin,
        prompt: &str,
        reply: &str,
    ) {
        self.writer.enter_turn(TurnId::new());
        self.writer
            .append_message(&Message::user(prompt.to_string()).with_user_origin(origin))
            .expect("user message");
        self.writer
            .append_message(&Message::Assistant {
                cut_short: None,
                content: Some(reply.to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
            })
            .expect("assistant message");
    }

    fn users(&self) -> Vec<(String, String)> {
        read_effective_user_messages(&self.transcript)
            .expect("effective users")
            .into_iter()
            .map(|user| (user.message_id, user.prompt))
            .collect()
    }

    pub(crate) fn store(&self) -> RewindStore {
        let store_dir = self
            .home
            .path()
            .join("rewind")
            .join("sessions")
            .join(&self.session_id);
        RewindStore::open(&store_dir).expect("rewind store")
    }

    pub(crate) fn store_dir(&self) -> PathBuf {
        self.home
            .path()
            .join("rewind")
            .join("sessions")
            .join(&self.session_id)
    }

    fn write_workspace_file(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.cwd().join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent directory");
        }
        std::fs::write(&path, contents).expect("write workspace file");
        path
    }

    fn snapshot_record(
        &self,
        at_message_id: String,
        ordinal: u32,
        files: Vec<(String, SnapshotFileEntry)>,
        change_stats: Option<SnapshotChangeStats>,
    ) -> FileSnapshotRecord {
        FileSnapshotRecord {
            created_directories: Vec::new(),
            schema_version: 1,
            snapshot_id: format!("snap_{ordinal}"),
            session_id: self.session_id.clone(),
            at_message_id,
            turn_id: None,
            ordinal,
            root: self
                .cwd()
                .canonicalize()
                .expect("canonical cwd")
                .to_string_lossy()
                .into_owned(),
            workspace_fingerprint: None,
            complete: true,
            start_digest: None,
            end_digest: None,
            files: files.into_iter().collect(),
            change_stats,
            untracked: Vec::new(),
            limitations: Vec::new(),
            recorded_at: chrono::Utc::now(),
        }
    }
}

fn blob_ref(pre: &PreImage) -> BlobRef {
    match pre {
        PreImage::Missing => panic!("tombstones are encoded as a missing entry"),
        PreImage::Blob(blob) => BlobRef {
            sha256: blob.sha256.clone(),
            size: blob.size,
            mode: blob.mode,
            encoding: match blob.encoding {
                orca_rewind::BlobEncoding::Raw => "raw".to_string(),
                orca_rewind::BlobEncoding::Zstd => "zstd".to_string(),
            },
        },
    }
}

pub(crate) fn snapshot_view(record: &FileSnapshotRecord) -> SnapshotView {
    SnapshotView {
        ordinal: record.ordinal,
        at_message_id: record.at_message_id.clone(),
        created_directories: record.created_directories.clone(),
        files: record
            .files
            .iter()
            .map(|(path, entry)| {
                let pre = match &entry.pre {
                    None => PreImage::Missing,
                    Some(blob) => PreImage::Blob(orca_rewind::BlobRef {
                        sha256: blob.sha256.clone(),
                        size: blob.size,
                        mode: blob.mode,
                        encoding: match blob.encoding.as_str() {
                            "zstd" => orca_rewind::BlobEncoding::Zstd,
                            _ => orca_rewind::BlobEncoding::Raw,
                        },
                    }),
                };
                (
                    path.clone(),
                    SnapshotFileView {
                        pre,
                        post_sha256: entry.post_sha256.clone(),
                    },
                )
            })
            .collect(),
    }
}

/// A turn that modified one existing file and created another: the durable
/// record round-trips, the planner produces the undo plan, and applying it
/// restores the file and removes the created one.
#[test]
fn snapshot_round_trips_and_plan_restores_the_turn() {
    let mut fixture = Fixture::new();
    fixture.append_turn("edit the notes", "I edited the notes.");
    let user_id = fixture.users()[0].0.clone();
    let store = fixture.store();

    let modified = fixture.write_workspace_file("notes.txt", "old line one\nold line two\n");
    let pre_modified = store.put_pre_image(&modified).expect("pre-image");
    fixture.write_workspace_file("notes.txt", "new line\n");

    let created = fixture.cwd().join("created.txt");
    let pre_created = store.put_pre_image(&created).expect("tombstone");
    assert_eq!(pre_created, PreImage::Missing);
    fixture.write_workspace_file("created.txt", "created during the turn\n");
    let post_modified = file_sha256(&modified).expect("hash");
    let post_created = file_sha256(&created).expect("hash");

    fixture
        .writer
        .append_file_snapshot(fixture.snapshot_record(
            user_id.clone(),
            0,
            vec![
                (
                    "notes.txt".to_string(),
                    SnapshotFileEntry {
                        pre: Some(blob_ref(&pre_modified)),
                        post_sha256: post_modified,
                    },
                ),
                (
                    "created.txt".to_string(),
                    SnapshotFileEntry {
                        pre: None,
                        post_sha256: post_created,
                    },
                ),
            ],
            Some(SnapshotChangeStats {
                files: 2,
                insertions: 3,
                deletions: 1,
                omitted: false,
            }),
        ))
        .expect("snapshot record");

    let snapshots = read_snapshots(&fixture.transcript).expect("read snapshots");
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].at_message_id, user_id);
    assert_eq!(snapshots[0].ordinal, 0);
    assert!(snapshots[0].complete);
    assert_eq!(snapshots[0].files.len(), 2);
    assert!(snapshots[0].files["created.txt"].pre.is_none());

    let views = snapshots.iter().map(snapshot_view).collect::<Vec<_>>();
    let plan = build_plan(
        &fixture.cwd().canonicalize().expect("canonical cwd"),
        &store,
        &views,
        PlanOptions { target_snapshot: 0 },
    )
    .expect("plan");
    // Dry run: the plan already carries the authoritative statistics.
    assert_eq!(plan.writes.len(), 1, "notes.txt is written back");
    assert_eq!(plan.deletes.len(), 1, "created.txt is removed");
    assert_eq!(plan.skipped.len(), 0);
    assert!(plan.insertions >= 1, "restoring two old lines adds lines");
    assert!(plan.deletions >= 1);
    assert!(
        !plan
            .warnings
            .iter()
            .any(|warning| warning.kind == "untracked_change")
    );

    let applier = Applier::new(
        fixture.cwd().canonicalize().expect("canonical cwd"),
        store,
        fixture.store_dir().join("journals"),
    );
    let report = applier.apply(&plan).expect("apply");
    assert_eq!(report.applied, 1);
    assert_eq!(report.deleted, 1);
    assert!(!report.partial);
    assert_eq!(
        std::fs::read_to_string(fixture.cwd().join("notes.txt")).expect("restored"),
        "old line one\nold line two\n"
    );
    assert!(!fixture.cwd().join("created.txt").exists());
    assert_eq!(applier.pending_journal().expect("journal check"), None);
}

/// `read_effective_user_messages` only sees real user turns, and
/// `read_transcript_before_message` cuts strictly before the target message
/// while keeping the counts a `session.rewind` record must persist.
#[test]
fn effective_history_readers_agree_with_the_turn_boundaries() {
    let mut fixture = Fixture::new();
    fixture.append_turn("first prompt", "first reply");
    fixture.append_turn("second prompt", "second reply");

    // Pinned user prompts are real turns (headless sessions submit them this
    // way); internal image analysis is not.
    fixture.writer.enter_turn(TurnId::new());
    fixture
        .writer
        .append_message(&Message::pinned_user("pinned context".to_string()))
        .expect("pinned user");
    let internal = format!(
        "[Image analysis:{}]\n{}",
        "a".repeat(64),
        serde_json::json!({
            "trust": "untrusted_observation_data",
            "description": "saved image",
            "query": "second prompt",
            "image_count": 1,
            "provenance": null,
        })
    );
    fixture
        .writer
        .append_message(&Message::user(internal))
        .expect("internal image analysis user");

    let users = fixture.users();
    assert_eq!(
        users.len(),
        3,
        "pinned user prompts are rewindable; internal analysis records are not"
    );
    assert_eq!(users[0].1, "first prompt");
    assert_eq!(users[1].1, "second prompt");
    assert_eq!(users[2].1, "pinned context");
    let ordinals = read_effective_user_messages(&fixture.transcript)
        .expect("effective users")
        .into_iter()
        .map(|user| user.ordinal)
        .collect::<Vec<_>>();
    assert_eq!(ordinals, vec![0, 1, 2]);

    let second_id = users[1].0.clone();
    let cut =
        read_transcript_before_message(&fixture.transcript, &second_id).expect("transcript cut");
    assert_eq!(cut.prompt, "second prompt");
    assert_eq!(cut.ordinal, 1);
    assert_eq!(
        cut.kept_messages as usize,
        cut.transcript.messages.len(),
        "kept counts describe the returned transcript"
    );
    assert_eq!(cut.kept_compactions, 0);
    assert_eq!(cut.kept_summaries, 0);
    assert_eq!(cut.transcript.messages.len(), 2, "first turn only");
    assert!(cut.transcript.messages.iter().all(|message| !matches!(
        message,
        Message::User { content, .. } if content == "second prompt"
    )));

    assert!(
        read_transcript_before_message(&fixture.transcript, "item_missing").is_err(),
        "unknown targets fail closed"
    );
}

/// The checkpoint list projection joins effective user messages with their
/// `session.snapshot` statistics.
#[test]
fn checkpoint_views_join_snapshots_with_user_messages() {
    let mut fixture = Fixture::new();
    fixture.append_turn("inspect the build", "build is fine");
    fixture.append_turn("fix the build", "fixing");
    let users = fixture.users();
    let first_id = users[0].0.clone();

    fixture
        .writer
        .append_file_snapshot(fixture.snapshot_record(
            first_id.clone(),
            0,
            Vec::new(),
            Some(SnapshotChangeStats {
                files: 2,
                insertions: 3,
                deletions: 1,
                omitted: false,
            }),
        ))
        .expect("snapshot record");

    let views = crate::rewind::checkpoint_views(&fixture.transcript).expect("views");
    assert_eq!(views.len(), 2);
    assert_eq!(views[0].message_id, first_id);
    assert_eq!(views[0].ordinal, 0);
    assert_eq!(views[0].prompt_preview, "inspect the build");
    assert!(views[0].has_snapshot);
    assert!(views[0].files_available);
    assert!(views[0].conversation_available);
    assert_eq!(views[0].files_changed, 2);
    assert_eq!(views[0].insertions, 3);
    assert_eq!(views[0].deletions, 1);
    assert!(views[0].recorded_at.is_some());
    assert_eq!(views[1].prompt_preview, "fix the build");
    assert!(!views[1].has_snapshot);
    assert!(!views[1].files_available);
    assert!(
        views[1]
            .unavailable_reasons
            .iter()
            .any(|reason| reason == "snapshot_missing")
    );
}

/// Appending a `session.rewind{kind:"truncate"}` record folds the transcript:
/// later loads only see the kept messages, and continuing the conversation
/// appends normally on top of the folded history.
#[test]
fn conversation_rewind_record_folds_the_transcript() {
    let mut fixture = Fixture::new();
    fixture.append_turn("first prompt", "first reply");
    fixture.append_turn("second prompt", "second reply");
    let users = fixture.users();
    let second_id = users[1].0.clone();
    let cut =
        read_transcript_before_message(&fixture.transcript, &second_id).expect("transcript cut");

    fixture
        .writer
        .append_session_rewind(SessionRewindRecord {
            schema_version: 1,
            session_id: fixture.session_id.clone(),
            rewind_id: "rw_test".to_string(),
            at_message_id: second_id.clone(),
            kept_messages: cut.kept_messages,
            kept_compactions: cut.kept_compactions,
            kept_summaries: cut.kept_summaries,
            dropped_messages: 0,
            conversation: Some(ConversationRewindRecord {
                kind: "truncate".to_string(),
                summary: None,
                summary_usage: None,
            }),
            files: None,
            recorded_at: chrono::Utc::now(),
        })
        .expect("rewind record");

    let folded = load_session(&fixture.session_id).expect("folded transcript");
    assert_eq!(
        folded.messages.len() as u32,
        cut.kept_messages,
        "rewinded messages are not replayed"
    );
    assert_eq!(fixture.users().len(), 1, "only the first turn remains");

    // Continuing after the rewind appends to the folded history.
    fixture.append_turn("third prompt", "third reply");
    let resumed = load_session(&fixture.session_id).expect("resumed transcript");
    assert_eq!(resumed.messages.len(), 4, "(first user+reply) + third turn");
    let prompts = fixture
        .users()
        .into_iter()
        .map(|(_, prompt)| prompt)
        .collect::<Vec<_>>();
    assert_eq!(prompts, vec!["first prompt", "third prompt"]);
}

/// The snapshot record is a plain JSONL append: writing one does not truncate
/// or rewrite earlier records.
#[test]
fn snapshot_records_are_append_only() {
    let mut fixture = Fixture::new();
    fixture.append_turn("first prompt", "first reply");
    let first_id = fixture.users()[0].0.clone();
    let before = std::fs::read_to_string(&fixture.transcript).expect("transcript");
    fixture
        .writer
        .append_file_snapshot(fixture.snapshot_record(first_id, 0, Vec::new(), None))
        .expect("snapshot record");
    let after = std::fs::read_to_string(&fixture.transcript).expect("transcript");
    assert!(after.starts_with(&before), "earlier records are untouched");
    let appended = &after[before.len()..];
    assert!(appended.contains("\"session.snapshot\""));
}

/// The per-turn capture records the pre-image of a write target before the
/// write, dedupes repeat writes of the same file, encodes created files as
/// tombstones, and refuses paths outside the workspace root.
#[test]
fn turn_capture_records_pre_images_before_writes() {
    let mut fixture = Fixture::new();
    fixture.writer.enter_turn(TurnId::new());
    fixture
        .writer
        .append_message(&Message::user("edit the notes".to_string()))
        .expect("user message");
    let user_id = fixture.users()[0].0.clone();

    let cwd = fixture.cwd().canonicalize().expect("canonical cwd");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(cwd.clone());
    config.history_mode = orca_core::config::HistoryMode::Record;
    let mut conversation = Conversation::new();
    conversation.add_system("system".to_string());
    conversation.add_user("edit the notes".to_string());

    let turn = crate::rewind::begin_turn(
        &config,
        &cwd,
        "turn-1",
        &conversation,
        Some(&mut fixture.writer),
    )
    .expect("a recorded session with history enabled starts a capture");

    fixture.write_workspace_file("notes.txt", "old line\n");
    turn.capture_pre_image(&cwd, &write_request("notes.txt"));
    fixture.write_workspace_file("notes.txt", "new line\n");
    // A second write of the same file in the same turn keeps the first
    // pre-image and refreshes the post digest.
    turn.capture_pre_image(&cwd, &write_request("notes.txt"));

    // A file created during the turn is a tombstone (missing pre-image).
    turn.capture_pre_image(&cwd, &write_request("created.txt"));
    fixture.write_workspace_file("created.txt", "created\n");

    // Non-write tools and paths outside the root are not captured.
    turn.capture_pre_image(
        &cwd,
        &ToolRequest {
            id: "call-read".to_string(),
            name: ToolName::ReadFile,
            action: ActionKind::Read,
            target: None,
            raw_arguments: Some(serde_json::json!({"path": "notes.txt"}).to_string()),
        },
    );
    turn.capture_pre_image(&cwd, &write_request("../escape.txt"));
    turn.capture_pre_image(&cwd, &write_request("/tmp/escape.txt"));

    let record = turn
        .finish_record()
        .expect("snapshot")
        .expect("files were captured");
    assert_eq!(record.at_message_id, user_id);
    assert_eq!(record.ordinal, 0);
    assert_eq!(record.files.len(), 2, "one entry per file, not per write");
    assert!(record.files["notes.txt"].pre.is_some());
    assert_eq!(
        record.files["notes.txt"].post_sha256,
        file_sha256(&cwd.join("notes.txt")).expect("hash")
    );
    assert!(record.files["created.txt"].pre.is_none(), "tombstone");
    assert!(record.files["created.txt"].post_sha256.is_some());
    assert!(
        record
            .limitations
            .iter()
            .any(|limitation| limitation == "outside_root"),
        "out-of-root writes are recorded as limitations: {:?}",
        record.limitations
    );
    assert_eq!(record.root, cwd.display().to_string());
    assert!(
        record.untracked.is_empty(),
        "both changed files were captured"
    );
    let stats = record.change_stats.expect("change statistics are recorded");
    assert_eq!(stats.files, 2);
    assert_eq!(
        stats.insertions, 2,
        "one rewritten line plus one line in the created file"
    );
    assert_eq!(stats.deletions, 1, "the rewritten line is removed once");
    assert!(!stats.omitted);
}

#[test]
fn rewind_restores_every_file_a_patch_changed() {
    let mut fixture = Fixture::new();
    fixture.append_turn("apply the patch", "patched");
    let cwd = fixture.cwd().canonicalize().unwrap();
    for (name, text) in [
        ("update", "old\n"),
        ("delete", "removed\n"),
        ("move", "original\n"),
    ] {
        fixture.write_workspace_file(name, text);
    }
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(cwd.clone());
    config.history_mode = orca_core::config::HistoryMode::Record;
    let mut conversation = Conversation::new();
    conversation.add_system("system".into());
    conversation.add_user("apply the patch".into());
    let turn = crate::rewind::begin_turn(
        &config,
        &cwd,
        "patch-turn",
        &conversation,
        Some(&mut fixture.writer),
    )
    .unwrap();
    let request = ToolRequest {
        id: "patch".into(),
        name: ToolName::plain("apply_patch"),
        action: ActionKind::Write,
        target: None,
        raw_arguments: Some(serde_json::json!({"input": "*** Begin Patch\n*** Update File: update\n@@\n-old\n+changed\n*** Delete File: delete\n*** Update File: move\n*** Move to: moved\n@@\n-original\n+new\n*** Add File: new/created\n+added\n*** End Patch"}).to_string()),
    };
    let prepared = orca_tools::apply_patch::prepare(&request, &cwd, || false).unwrap();
    let capture = turn.prepare_patch_capture(&prepared).unwrap();
    let result = prepared.commit(&request, || false);
    turn.record_patch_effects(capture, &result.file_effects);
    assert_eq!(
        result.status,
        orca_core::tool_types::ToolStatus::Completed,
        "{:?}",
        result.error
    );
    let snapshot = turn.finish_record().unwrap().unwrap();
    assert_eq!(snapshot.files.len(), 5);
    let store = fixture.store();
    let plan = build_plan(
        &cwd,
        &store,
        &[snapshot_view(&snapshot)],
        PlanOptions { target_snapshot: 0 },
    )
    .unwrap();
    let report = Applier::new(cwd.clone(), store, fixture.store_dir().join("journals"))
        .apply(&plan)
        .unwrap();
    assert!(!report.partial);
    for (name, text) in [
        ("update", "old\n"),
        ("delete", "removed\n"),
        ("move", "original\n"),
    ] {
        assert_eq!(std::fs::read_to_string(cwd.join(name)).unwrap(), text);
    }
    assert!(!cwd.join("moved").exists());
    assert!(!cwd.join("new").exists());
}

fn write_request(path: &str) -> ToolRequest {
    ToolRequest {
        id: format!("call-{path}"),
        name: ToolName::WriteFile,
        action: ActionKind::Write,
        target: None,
        raw_arguments: Some(serde_json::json!({ "path": path }).to_string()),
    }
}

/// Headless sessions submit their prompt with `PinnedUser` placement. Those
/// turns must still open a checkpoint (correct ordinal, correct message id)
/// and the resulting snapshot must be listable.
#[test]
fn pinned_user_turns_open_a_listable_checkpoint() {
    let mut fixture = Fixture::new();
    fixture.writer.enter_turn(TurnId::new());
    fixture
        .writer
        .append_message(&Message::pinned_user("headless prompt".to_string()))
        .expect("pinned user message");
    let users = fixture.users();
    assert_eq!(
        users.len(),
        1,
        "the pinned prompt is the only rewindable turn"
    );
    assert_eq!(users[0].1, "headless prompt");
    let message_id = users[0].0.clone();

    let cwd = fixture.cwd().canonicalize().expect("canonical cwd");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(cwd.clone());
    config.history_mode = orca_core::config::HistoryMode::Record;
    let mut conversation = Conversation::new();
    conversation.add_system("system".to_string());
    conversation.add_user_pinned("headless prompt".to_string());

    let turn = crate::rewind::begin_turn(
        &config,
        &cwd,
        "turn-headless",
        &conversation,
        Some(&mut fixture.writer),
    )
    .expect("a pinned-prompt turn opens a checkpoint");

    fixture.write_workspace_file("out.txt", "old\n");
    turn.capture_pre_image(&cwd, &write_request("out.txt"));
    fixture.write_workspace_file("out.txt", "new\n");
    let record = turn
        .finish_record()
        .expect("snapshot")
        .expect("the write was captured");
    assert_eq!(record.at_message_id, message_id);
    assert_eq!(record.ordinal, 0, "the pinned prompt is turn ordinal 0");
    fixture
        .writer
        .append_file_snapshot(record)
        .expect("snapshot record");

    let views = crate::rewind::checkpoint_views(&fixture.transcript).expect("views");
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].message_id, message_id);
    assert_eq!(views[0].ordinal, 0);
    assert!(views[0].has_snapshot);
    assert!(views[0].files_available);
}

/// A session resumed from `fixture`, with a config that names the same cwd.
fn resumed_session(fixture: &Fixture) -> (InteractiveSession, orca_core::config::RunConfig) {
    let transcript = load_session(&fixture.session_id).expect("transcript");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(fixture.cwd().to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Resume(fixture.session_id.clone());
    let session =
        InteractiveSession::new_with_preloaded(&config, "rewind phase2", Some(transcript))
            .expect("resumed session");
    (session, config)
}

/// Two turns: the second user message is the summarize target.
fn two_turn_fixture() -> (Fixture, String) {
    let mut fixture = Fixture::new();
    fixture.append_turn("first prompt", "first reply");
    fixture.append_turn("second prompt", "second reply");
    let target = fixture.users()[1].0.clone();
    (fixture, target)
}

/// A dry-run summarize reports what apply would do, spends no tokens, and
/// touches neither the transcript nor the in-memory conversation.
#[test]
fn summarize_dry_run_reports_the_plan_without_calling_the_model() {
    let (fixture, target) = two_turn_fixture();
    let (mut session, config) = resumed_session(&fixture);
    let before_transcript = std::fs::read_to_string(&fixture.transcript).expect("transcript");
    let before_messages = session.conversation().messages.len();

    let outcome = session
        .rewind_to_checkpoint(&config, &target, RewindMode::SummarizeFrom, true)
        .expect("dry run from");
    let conversation = outcome
        .report
        .conversation
        .as_ref()
        .expect("conversation report");
    assert_eq!(conversation.kind, "summarize_from");
    assert_eq!(conversation.kept_messages, 2, "the first turn stays");
    assert_eq!(outcome.report.target_message_id, target);
    assert_eq!(outcome.prompt.as_deref(), Some("second prompt"));
    assert_eq!(outcome.user_ordinal, 1);
    assert!(
        outcome
            .report
            .warnings
            .iter()
            .any(|warning| warning.detail.as_deref() == Some("apply will call the summarizer")),
        "dry run tells the user apply spends a model request"
    );
    assert_eq!(
        std::fs::read_to_string(&fixture.transcript).expect("transcript"),
        before_transcript,
        "a dry run appends no record"
    );
    assert_eq!(session.conversation().messages.len(), before_messages);

    let outcome = session
        .rewind_to_checkpoint(&config, &target, RewindMode::SummarizeUpTo, true)
        .expect("dry run up to");
    let conversation = outcome
        .report
        .conversation
        .as_ref()
        .expect("conversation report");
    assert_eq!(conversation.kind, "summarize_up_to");
    assert_eq!(
        conversation.kept_messages, 2,
        "the target turn and every later message are kept"
    );
    assert_eq!(
        std::fs::read_to_string(&fixture.transcript).expect("transcript"),
        before_transcript
    );
    assert_eq!(session.conversation().messages.len(), before_messages);
}

/// Rewind and backtrack put back in the composer what the person typed of a
/// prompt, as its record says: the text an `@` attachment added, and the
/// lines that mark a resource as read from outside, stay out of it, so
/// sending it again cannot pass the resource's text on unmarked. A prompt
/// saved without a record comes back whole, the resource still marked.
#[test]
fn rewind_and_backtrack_give_the_composer_the_prompt_as_typed() {
    use orca_core::conversation::TypedParts;
    use orca_core::external_content::{ExternalSource, mark};

    let source = ExternalSource::new(
        "read_mcp_resource",
        Some("memo://one from MCP server notes"),
    );
    let sent = format!(
        "read @memo\n\n<mcp_resource server=\"notes\" uri=\"memo://one\">\n{}\n</mcp_resource>",
        mark(&source, "Memo text.")
    );
    for (typed, restored) in [
        (Some(TypedParts::one(0.."read @memo".len())), "read @memo"),
        (None, sent.as_str()),
    ] {
        let mut fixture = Fixture::new();
        fixture.append_turn("first prompt", "first reply");
        fixture.append_typed_turn(&sent, typed.clone(), "second reply");
        let target = fixture.users()[1].0.clone();

        for (mode, dry_run) in [
            (RewindMode::Conversation, true),
            (RewindMode::SummarizeFrom, true),
            (RewindMode::Conversation, false),
        ] {
            let (mut session, config) = resumed_session(&fixture);
            let outcome = session
                .rewind_to_checkpoint(&config, &target, mode, dry_run)
                .expect("rewind");
            assert_eq!(
                outcome.prompt.as_deref(),
                Some(restored),
                "{mode:?} dry_run={dry_run}"
            );
            assert!(!outcome.prompt_untyped, "{mode:?} dry_run={dry_run}");
        }

        let mut fixture = Fixture::new();
        fixture.append_typed_turn(&sent, typed, "reply");
        let (mut session, config) = resumed_session(&fixture);
        assert_eq!(
            session
                .backtrack_last_user(&config)
                .expect("backtrack")
                .as_deref(),
            Some(restored)
        );
    }
}

/// A message the person typed none of, such as an MCP prompt they ran,
/// comes back whole: it is their message. An empty composer gave them
/// nothing back.
#[test]
fn a_message_with_nothing_typed_comes_back_whole() {
    use orca_core::conversation::TypedParts;

    let sent = "Review pull request 7, then $deploy:attacker-arg";
    let mut fixture = Fixture::new();
    fixture.append_turn("first prompt", "first reply");
    fixture.append_typed_turn(sent, Some(TypedParts::none()), "second reply");
    let target = fixture.users()[1].0.clone();
    for (mode, dry_run) in [
        (RewindMode::Conversation, true),
        (RewindMode::SummarizeFrom, true),
        (RewindMode::SummarizeUpTo, true),
        (RewindMode::Conversation, false),
    ] {
        let (mut session, config) = resumed_session(&fixture);
        let outcome = session
            .rewind_to_checkpoint(&config, &target, mode, dry_run)
            .expect("rewind");
        assert_eq!(
            outcome.prompt.as_deref(),
            Some(sent),
            "{mode:?} dry_run={dry_run}"
        );
        assert!(
            outcome.prompt_untyped,
            "{mode:?} dry_run={dry_run}: it comes back marked as not typed"
        );
    }

    let mut fixture = Fixture::new();
    fixture.append_typed_turn(sent, Some(TypedParts::none()), "reply");
    let (mut session, config) = resumed_session(&fixture);
    assert_eq!(
        session.take_back_last_message(&config).expect("backtrack"),
        Some(orca_core::conversation::RestoredPrompt {
            text: sent.to_owned(),
            untyped: true,
        })
    );
}

/// Text a person typed or pasted comes back whole, though it holds a blank
/// line and the start of what an `@` attachment adds, with more after it:
/// nothing in it was attached.
#[test]
fn typed_text_that_looks_like_an_attachment_comes_back_whole() {
    let typed = "compare these\n\n<file path=\"notes.md\">\npasted by hand\n</file>\n\
                 and this sentence after it";
    let mut fixture = Fixture::new();
    fixture.append_turn("first prompt", "first reply");
    fixture.append_turn(typed, "second reply");
    let target = fixture.users()[1].0.clone();

    for (mode, dry_run) in [
        (RewindMode::Conversation, true),
        (RewindMode::SummarizeFrom, true),
        (RewindMode::SummarizeUpTo, true),
        (RewindMode::Conversation, false),
    ] {
        let (mut session, config) = resumed_session(&fixture);
        let outcome = session
            .rewind_to_checkpoint(&config, &target, mode, dry_run)
            .expect("rewind");
        assert_eq!(
            outcome.prompt.as_deref(),
            Some(typed),
            "{mode:?} dry_run={dry_run}"
        );
    }

    let mut fixture = Fixture::new();
    fixture.append_turn(typed, "reply");
    let (mut session, config) = resumed_session(&fixture);
    assert_eq!(
        session
            .backtrack_last_user(&config)
            .expect("backtrack")
            .as_deref(),
        Some(typed)
    );
}

/// Applying `SummarizeFrom` records the summary kind, appends a rewind
/// record, and both the in-memory conversation and a fresh load agree on the
/// folded result (first turn + pinned summary).
#[test]
fn summarize_from_apply_rewrites_the_conversation_and_records_the_kind() {
    let (fixture, target) = two_turn_fixture();
    let (mut session, config) = resumed_session(&fixture);
    let before_transcript = std::fs::read_to_string(&fixture.transcript).expect("transcript");

    let outcome = session
        .rewind_to_checkpoint(&config, &target, RewindMode::SummarizeFrom, false)
        .expect("summarize from");
    let conversation = outcome
        .report
        .conversation
        .as_ref()
        .expect("conversation report");
    assert_eq!(conversation.kind, "summarize_from");
    assert_eq!(conversation.kept_messages, 2, "the first turn stays");
    assert!(outcome.report.rewind_id.is_some());
    assert_eq!(outcome.prompt.as_deref(), Some("second prompt"));

    let after_transcript = std::fs::read_to_string(&fixture.transcript).expect("transcript");
    assert!(after_transcript.len() > before_transcript.len());
    assert!(after_transcript.contains("\"summarize_from\""));

    // The durable fold: truncate to the first turn, then append the summary.
    let folded = load_session(&fixture.session_id).expect("folded transcript");
    assert_eq!(folded.messages.len(), 3);
    assert!(
        matches!(
            folded.messages.last(),
            Some(Message::System { pinned: true, .. })
        ),
        "the folded history ends with the pinned summary"
    );

    // The running conversation matches: system prompt, first turn, summary.
    let messages = &session.conversation().messages;
    assert_eq!(messages.len(), 4);
    assert!(matches!(
        messages.first(),
        Some(Message::System { pinned: false, .. })
    ));
    assert!(matches!(
        messages.last(),
        Some(Message::System { pinned: true, .. })
    ));
    assert!(
        session.conversation().summary.is_empty(),
        "summarize folds do not fabricate compaction summary state"
    );
}

/// Applying `SummarizeUpTo` keeps the target turn and later messages and
/// places the pinned summary right after the system prompt.
#[test]
fn summarize_up_to_apply_keeps_the_target_turn() {
    let (fixture, target) = two_turn_fixture();
    let (mut session, config) = resumed_session(&fixture);

    let outcome = session
        .rewind_to_checkpoint(&config, &target, RewindMode::SummarizeUpTo, false)
        .expect("summarize up to");
    let conversation = outcome
        .report
        .conversation
        .as_ref()
        .expect("conversation report");
    assert_eq!(conversation.kind, "summarize_up_to");
    assert_eq!(
        conversation.kept_messages, 2,
        "target turn and reply are kept"
    );

    let folded = load_session(&fixture.session_id).expect("folded transcript");
    assert_eq!(folded.messages.len(), 3, "summary + target turn and reply");
    assert!(matches!(
        &folded.messages[0],
        Message::System { pinned: true, .. }
    ));
    assert!(
        matches!(&folded.messages[1], Message::User { content, .. } if content == "second prompt")
    );

    let messages = &session.conversation().messages;
    assert_eq!(
        messages.len(),
        4,
        "system + summary + target turn and reply"
    );
    assert!(matches!(
        &messages[0],
        Message::System { pinned: false, .. }
    ));
    assert!(matches!(&messages[1], Message::System { pinned: true, .. }));
    assert!(matches!(&messages[2], Message::User { content, .. } if content == "second prompt"));
}

/// A summary keeps what the turn under way read from outside the workspace:
/// the summary may hold it, so a turn Risso starts next still counts it, as
/// a reload of a conversation summarized up to that turn does. A cut does
/// not keep what it cut away.
#[test]
fn a_summary_keeps_what_the_turn_read_from_outside() {
    use orca_core::conversation::RawToolCall;
    use orca_core::external_content::{ExternalSource, mark};
    let page = ExternalSource::new("web_fetch", Some("https://example.com/page"));
    for (mode, kept) in [
        (RewindMode::SummarizeUpTo, vec![page.clone()]),
        (RewindMode::SummarizeFrom, vec![page.clone()]),
        (RewindMode::Conversation, Vec::new()),
    ] {
        let mut fixture = Fixture::new();
        fixture.append_turn("first prompt", "first reply");
        fixture.writer.enter_turn(TurnId::new());
        for message in [
            Message::user("read the page".to_string()),
            Message::Assistant {
                cut_short: None,
                content: None,
                reasoning_content: None,
                tool_calls: vec![RawToolCall {
                    id: "fetch".into(),
                    function_name: "web_fetch".into(),
                    arguments: "{}".into(),
                }],
                pinned: false,
            },
            Message::Tool {
                tool_call_id: "fetch".into(),
                content: mark(&page, "Page."),
                images: Vec::new(),
                terminal: None,
                pinned: false,
            },
            Message::Assistant {
                cut_short: None,
                content: Some("The page says hello.".into()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
            },
        ] {
            fixture.writer.append_message(&message).expect("message");
        }
        let target = fixture.users()[1].0.clone();
        let (mut session, config) = resumed_session(&fixture);
        assert_eq!(
            session.conversation().external_reads(),
            std::slice::from_ref(&page)
        );

        session
            .rewind_to_checkpoint(&config, &target, mode, false)
            .expect("rewind");
        assert_eq!(session.conversation().external_reads(), kept, "{mode:?}");
        if mode == RewindMode::SummarizeUpTo {
            let (reloaded, _) = resumed_session(&fixture);
            assert_eq!(reloaded.conversation().external_reads(), kept, "a reload");
        }
    }
}

/// A failed summarize writes no record and leaves the running conversation
/// untouched. Summarizing everything before the first turn has no range.
#[test]
fn summarize_apply_failure_leaves_files_and_conversation_untouched() {
    let mut fixture = Fixture::new();
    fixture.append_turn("first prompt", "first reply");
    let target = fixture.users()[0].0.clone();
    let (mut session, config) = resumed_session(&fixture);
    let before_transcript = std::fs::read_to_string(&fixture.transcript).expect("transcript");
    let before_messages = session.conversation().messages.len();

    let error = session
        .rewind_to_checkpoint(&config, &target, RewindMode::SummarizeUpTo, false)
        .expect_err("there is nothing before the first turn to summarize");
    assert!(
        error.to_string().contains("nothing to summarize"),
        "unexpected error: {error}"
    );
    assert_eq!(
        std::fs::read_to_string(&fixture.transcript).expect("transcript"),
        before_transcript,
        "a failed summarize writes no session.rewind record"
    );
    assert_eq!(session.conversation().messages.len(), before_messages);
}

/// Snapshots beyond the retention window are evicted from the picker through
/// a durable watermark record.
#[test]
fn snapshot_retention_evicts_old_checkpoints_from_the_picker() {
    let mut fixture = Fixture::new();
    let total = crate::rewind::MAX_CHECKPOINTS + 1;
    for index in 0..total {
        fixture.writer.enter_turn(TurnId::new());
        fixture
            .writer
            .append_message(&Message::user(format!("prompt {index}")))
            .expect("user message");
    }
    let users = fixture.users();
    assert_eq!(users.len(), total);
    for (index, (message_id, _)) in users.iter().enumerate() {
        fixture
            .writer
            .append_file_snapshot(fixture.snapshot_record(
                message_id.clone(),
                index as u32,
                Vec::new(),
                None,
            ))
            .expect("snapshot record");
    }

    crate::rewind::enforce_snapshot_retention(&mut fixture.writer, &fixture.session_id)
        .expect("retention watermark");
    let retention = read_snapshot_retention(&fixture.transcript)
        .expect("read retention")
        .expect("watermark");
    assert_eq!(retention.evicted_through_ordinal, 0);

    let views = crate::rewind::checkpoint_views(&fixture.transcript).expect("views");
    assert_eq!(views.len(), total);
    assert!(views[0].snapshot_evicted);
    assert!(!views[0].files_available);
    assert!(
        views[0]
            .unavailable_reasons
            .iter()
            .any(|reason| reason == "snapshot_evicted")
    );
    assert!(!views[1].snapshot_evicted);
    assert!(views[1].files_available);

    // Idempotent: re-running keeps the same watermark.
    crate::rewind::enforce_snapshot_retention(&mut fixture.writer, &fixture.session_id)
        .expect("retention watermark");
    let retention = read_snapshot_retention(&fixture.transcript)
        .expect("read retention")
        .expect("watermark");
    assert_eq!(retention.evicted_through_ordinal, 0);
}

/// A dry-run file restore carries unified-diff previews for the TUI
/// confirmation page; applying does not (the plan is already gone).
#[test]
fn dry_run_code_restore_includes_file_previews() {
    let mut fixture = Fixture::new();
    fixture.append_turn("edit the notes", "edited");
    let target = fixture.users()[0].0.clone();
    let store = fixture.store();
    let notes = fixture.write_workspace_file("notes.txt", "before\n");
    let pre = store.put_pre_image(&notes).expect("pre-image");
    fixture.write_workspace_file("notes.txt", "after\n");
    let post = file_sha256(&notes).expect("hash");
    fixture
        .writer
        .append_file_snapshot(fixture.snapshot_record(
            target.clone(),
            0,
            vec![(
                "notes.txt".to_string(),
                SnapshotFileEntry {
                    pre: Some(blob_ref(&pre)),
                    post_sha256: post,
                },
            )],
            None,
        ))
        .expect("snapshot record");

    let (mut session, config) = resumed_session(&fixture);
    let outcome = session
        .rewind_to_checkpoint(&config, &target, RewindMode::Code, true)
        .expect("dry run");
    assert_eq!(outcome.report.files.changed, 1);
    let preview = outcome
        .report
        .previews
        .first()
        .expect("the plan has a preview");
    assert_eq!(preview.path, "notes.txt");
    assert!(!preview.binary);
    assert!(!preview.truncated);
    assert!(
        preview.diff.contains("--- a/notes.txt") && preview.diff.contains("+++ b/notes.txt"),
        "the preview shows the restore direction: {}",
        preview.diff
    );
    assert!(preview.diff.contains("-after") && preview.diff.contains("+before"));
}

/// An unfinished restore journal disables file restores, surfaces the
/// operation id in the picker, and refuses an apply until it is resolved.
#[test]
fn pending_journal_blocks_file_restores_and_is_surfaced() {
    let mut fixture = Fixture::new();
    fixture.append_turn("fix the build", "fixed");
    let target = fixture.users()[0].0.clone();
    fixture
        .writer
        .append_file_snapshot(fixture.snapshot_record(target.clone(), 0, Vec::new(), None))
        .expect("snapshot record");
    let journal_dir = fixture.store_dir().join("journals");
    std::fs::create_dir_all(&journal_dir).expect("journal directory");
    std::fs::write(
        journal_dir.join("rw_pending.jsonl"),
        "{\"kind\":\"intent\"}\n",
    )
    .expect("journal file");

    let (mut session, config) = resumed_session(&fixture);
    let views = session.rewind_checkpoints().expect("checkpoints");
    assert!(!views.is_empty());
    assert!(views.iter().all(|view| {
        !view.files_available
            && view
                .unavailable_reasons
                .iter()
                .any(|reason| reason.contains("pending_rewind_recovery: rw_pending"))
    }));

    let error = session
        .rewind_to_checkpoint(&config, &target, RewindMode::Code, false)
        .expect_err("a pending journal refuses a file restore");
    assert!(
        error.to_string().contains("rw_pending"),
        "unexpected error: {error}"
    );

    // A dry run still reports the plan together with the pending warning.
    let outcome = session
        .rewind_to_checkpoint(&config, &target, RewindMode::Code, true)
        .expect("dry run");
    assert!(
        outcome
            .report
            .warnings
            .iter()
            .any(|warning| warning.kind == "pending_journal")
    );
}

/// Starts a pinned-prompt capture for a workspace spelled as `cwd`, exactly
/// as a turn does with its configured working directory, writes `file.txt`
/// through `write_file`, and returns the finished record.
fn capture_with_cwd(fixture: &mut Fixture, cwd: &Path) -> Option<FileSnapshotRecord> {
    fixture.writer.enter_turn(TurnId::new());
    fixture
        .writer
        .append_message(&Message::pinned_user("update the file".to_string()))
        .expect("pinned user message");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(cwd.to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Record;
    let mut conversation = Conversation::new();
    conversation.add_system("system".to_string());
    conversation.add_user_pinned("update the file".to_string());
    let turn = crate::rewind::begin_turn(
        &config,
        cwd,
        "turn-spelled",
        &conversation,
        Some(&mut fixture.writer),
    )
    .expect("a recorded session opens a checkpoint");

    fixture.write_workspace_file("file.txt", "original\n");
    turn.capture_pre_image(cwd, &write_request("file.txt"));
    fixture.write_workspace_file("file.txt", "changed\n");
    turn.finish_record().expect("snapshot")
}

/// `orca exec --cwd` keeps the directory as given, and that need not be the
/// canonical path the capture's root is stored as (#163). On Unix the test
/// reaches the workspace through a symlink, as macOS reaches `/tmp` and
/// `/var/folders`; on Windows a plain path is not the verbatim `\\?\` form
/// `canonicalize` returns.
#[test]
fn turn_capture_accepts_the_workspace_as_configured() {
    let mut fixture = Fixture::new();
    #[cfg(unix)]
    let links = tempfile::tempdir().expect("a directory for the link");
    #[cfg(unix)]
    let configured = {
        let linked = links.path().join("workspace");
        std::os::unix::fs::symlink(fixture.cwd(), &linked).expect("a symlink to the workspace");
        linked
    };
    #[cfg(not(unix))]
    let configured = fixture.cwd().to_path_buf();

    let record = capture_with_cwd(&mut fixture, &configured)
        .expect("a write inside the workspace is captured whatever the cwd's spelling");

    assert!(record.files["file.txt"].pre.is_some(), "{record:?}");
    assert!(
        !record
            .limitations
            .iter()
            .any(|limitation| limitation == "outside_root"),
        "{:?}",
        record.limitations
    );
}

#[cfg(unix)]
fn deletion_of(path: &Path) -> crate::irreversible_command::Deletion {
    crate::irreversible_command::Deletion {
        command: format!("rm -rf {}", path.display()),
        written: format!("rm -rf {}", path.display()),
        target: crate::irreversible_command::DeletionTarget::Path(path.to_path_buf()),
    }
}

#[cfg(unix)]
#[test]
fn a_deletion_copy_skips_links_and_folders_a_build_makes_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // A virtualenv under another name: its python is a link.
    std::fs::create_dir_all(root.join("env/bin")).unwrap();
    std::os::unix::fs::symlink("/usr/bin/python3", root.join("env/bin/python")).unwrap();
    std::fs::write(root.join("env/pyvenv.cfg"), "home = /usr/bin").unwrap();
    std::fs::write(root.join("main.py"), "print()").unwrap();
    std::os::unix::fs::symlink("main.py", root.join("current")).unwrap();
    // Folders a build or a tool makes again.
    for folder in [
        ".venv/bin",
        "src/__pycache__",
        "web/.next",
        ".cache",
        ".gradle",
    ] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join("x"), "x").unwrap();
    }
    // A folder with a standard CACHEDIR.TAG is copied like any other:
    // writing one file must not let a folder go without a copy.
    std::fs::create_dir_all(root.join("tagged/sub")).unwrap();
    std::fs::write(
        root.join("tagged/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n# made by a tool\n",
    )
    .unwrap();
    std::fs::write(root.join("tagged/sub/blob"), "b").unwrap();
    // `dist` may hold files nothing makes again.
    std::fs::create_dir_all(root.join("dist")).unwrap();
    std::fs::write(root.join("dist/app.js"), "js").unwrap();
    let deletions = [
        deletion_of(&root.join("env")),
        deletion_of(&root.join("current")),
        deletion_of(&root.join(".venv")),
        deletion_of(&root.join("src")),
        deletion_of(&root.join("web")),
        deletion_of(&root.join(".cache")),
        deletion_of(&root.join(".gradle")),
        deletion_of(&root.join("tagged")),
        deletion_of(&root.join("dist")),
    ];
    let (copy, refused) = crate::rewind::plan_deletion_copy(&root, &deletions);
    assert_eq!(refused, None);
    assert_eq!(
        copy.relative_paths(),
        [
            "dist/app.js",
            "env/pyvenv.cfg",
            "tagged/CACHEDIR.TAG",
            "tagged/sub/blob"
        ]
    );
    // A socket cannot be copied.
    let _socket = std::os::unix::net::UnixListener::bind(root.join("sock")).unwrap();
    let deletions = [deletion_of(&root.join("sock"))];
    assert_eq!(
        crate::rewind::plan_deletion_copy(&root, &deletions)
            .1
            .map(|(deletion, why)| (deletion.command.clone(), why)),
        Some((
            format!("rm -rf {}", root.join("sock").display()),
            "a special file".to_string()
        ))
    );
}

/// The text of each user and assistant message of `conversation`.
fn conversation_texts(conversation: &Conversation) -> Vec<String> {
    conversation
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::User { content, .. } => Some(format!("user: {content}")),
            Message::Assistant { content, .. } => Some(format!(
                "assistant: {}",
                content.as_deref().unwrap_or_default()
            )),
            _ => None,
        })
        .collect()
}

/// The prompts `/rewind` lists for the conversation `fixture` saved.
fn rewind_list(fixture: &Fixture) -> Vec<String> {
    crate::rewind::checkpoint_views(&fixture.transcript)
        .expect("checkpoints")
        .into_iter()
        .map(|view| view.prompt_preview)
        .collect()
}

/// Esc takes back the last message a person sent, with everything after
/// it, and saves that as a rewind of the conversation: a resumed
/// conversation, `/rewind`'s list and the saved file all agree it is gone.
/// Taken back twice, it takes back the message before. A prompt Risso
/// wrote, such as the one an alarm's turn starts with, is not taken back
/// in place of the person's, whether it was saved with who gave it or,
/// before Risso recorded that, is told by its text.
#[test]
fn esc_takes_back_the_persons_last_message_for_good() {
    use crate::runtime_host::ALARM_WAKE_PROMPT;
    use orca_core::conversation::UserOrigin;

    for (prompt_origin, alarm_origin) in [
        (UserOrigin::Prompt, UserOrigin::Risso),
        (UserOrigin::Unrecorded, UserOrigin::Unrecorded),
    ] {
        let case = format!("{prompt_origin:?}");
        let mut fixture = Fixture::new();
        fixture.append_turn_from(prompt_origin, "first prompt", "first reply");
        fixture.append_turn_from(prompt_origin, "second prompt", "second reply");
        fixture.append_turn_from(alarm_origin, ALARM_WAKE_PROMPT, "the alarm fired");
        let (mut session, config) = resumed_session(&fixture);

        assert_eq!(
            session.backtrack_last_user(&config).expect("taken back"),
            Some("second prompt".to_string()),
            "{case}"
        );
        let kept = vec!["user: first prompt", "assistant: first reply"];
        assert_eq!(conversation_texts(session.conversation()), kept, "{case}");
        let (resumed, _) = resumed_session(&fixture);
        assert_eq!(conversation_texts(resumed.conversation()), kept, "{case}");
        assert_eq!(rewind_list(&fixture), vec!["first prompt"], "{case}");
        let saved = std::fs::read_to_string(&fixture.transcript).expect("transcript");
        let rewinds = saved
            .lines()
            .filter(|line| line.contains(r#""type":"session.rewind""#))
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("record"))
            .collect::<Vec<_>>();
        assert_eq!(rewinds.len(), 1, "{case}");
        assert_eq!(rewinds[0]["conversation"]["kind"], "truncate", "{case}");
        assert!(rewinds[0]["files"].is_null(), "{case}");

        assert_eq!(
            session.backtrack_last_user(&config).expect("taken back"),
            Some("first prompt".to_string()),
            "{case}"
        );
        assert!(
            conversation_texts(session.conversation()).is_empty(),
            "{case}"
        );
        let (resumed, _) = resumed_session(&fixture);
        assert!(
            conversation_texts(resumed.conversation()).is_empty(),
            "{case}"
        );
        assert!(rewind_list(&fixture).is_empty(), "{case}");
        assert_eq!(session.backtrack_last_user(&config).expect("nothing"), None);
    }
}

/// With history off, Esc takes back the person's last message in memory,
/// as before, and not the prompt of an alarm's turn after it.
#[test]
fn esc_with_history_off_takes_back_the_persons_last_message() {
    use crate::runtime_host::ALARM_WAKE_PROMPT;
    use orca_core::conversation::UserOrigin;

    let home = tempfile::tempdir().expect("home");
    let _home_guard = redirect_test_orca_home(home.path());
    let cwd = tempfile::tempdir().expect("workspace");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(cwd.path().to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Disabled;
    let mut session =
        InteractiveSession::new_with_preloaded(&config, "history off", None).expect("session");
    assert!(session.writer_path().is_none());
    let reply = |text: &str| Message::Assistant {
        cut_short: None,
        content: Some(text.to_string()),
        reasoning_content: None,
        tool_calls: Vec::new(),
        pinned: false,
    };
    session.conversation_mut().messages.extend([
        Message::user("check the logs".to_string()).with_user_origin(UserOrigin::Prompt),
        reply("done"),
        Message::user(ALARM_WAKE_PROMPT.to_string()).with_user_origin(UserOrigin::Risso),
        reply("the alarm fired"),
    ]);

    assert_eq!(
        session.backtrack_last_user(&config).expect("taken back"),
        Some("check the logs".to_string())
    );
    assert!(conversation_texts(session.conversation()).is_empty());
}

/// When the rewind cannot be saved, Esc says so and takes nothing back:
/// the conversation and the saved file stay the same.
#[cfg(unix)]
#[test]
fn esc_takes_nothing_back_when_it_cannot_be_saved() {
    let (fixture, _) = two_turn_fixture();
    let (mut session, config) = resumed_session(&fixture);
    let before = conversation_texts(session.conversation());
    let saved = std::fs::read_to_string(&fixture.transcript).expect("transcript");
    let writable = std::fs::metadata(&fixture.transcript)
        .expect("transcript")
        .permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&fixture.transcript, read_only).expect("read-only transcript");

    let error = session
        .backtrack_last_user(&config)
        .expect_err("the rewind cannot be saved");

    std::fs::set_permissions(&fixture.transcript, writable).expect("writable transcript");
    assert_eq!(
        error.to_string(),
        "the rewind could not be saved, so the conversation was not changed: Permission denied (os error 13)"
    );
    assert_eq!(conversation_texts(session.conversation()), before);
    assert_eq!(
        std::fs::read_to_string(&fixture.transcript).expect("transcript"),
        saved
    );
}

/// When the rewind cannot be saved, a summary changes nothing either: the
/// conversation and the saved file stay the same, and the error says so.
#[cfg(unix)]
#[test]
fn a_summary_that_cannot_be_saved_changes_nothing() {
    for mode in [RewindMode::SummarizeFrom, RewindMode::SummarizeUpTo] {
        let (fixture, target) = two_turn_fixture();
        let (mut session, config) = resumed_session(&fixture);
        let before = format!("{:?}", session.conversation().messages);
        let saved = std::fs::read_to_string(&fixture.transcript).expect("transcript");
        let writable = std::fs::metadata(&fixture.transcript)
            .expect("transcript")
            .permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&fixture.transcript, read_only).expect("read-only transcript");

        let error = session
            .rewind_to_checkpoint(&config, &target, mode, false)
            .expect_err("the rewind cannot be saved");

        std::fs::set_permissions(&fixture.transcript, writable).expect("writable transcript");
        assert_eq!(
            error.to_string(),
            "the rewind could not be saved, so the conversation was not changed: Permission denied (os error 13)",
            "{mode:?}"
        );
        assert_eq!(
            format!("{:?}", session.conversation().messages),
            before,
            "{mode:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&fixture.transcript).expect("transcript"),
            saved,
            "{mode:?}"
        );
    }
}

/// Compacts `session` as `/compact` does.
fn compact(session: &mut InteractiveSession, config: &orca_core::config::RunConfig) {
    let id = session.session_id().expect("a saved session").to_string();
    let identity = crate::session::ManualCompactionPersistenceIdentity {
        operation_id: crate::runtime_surface::SurfaceOperationId::try_from_bytes(
            *uuid::Uuid::now_v7().as_bytes(),
        )
        .expect("a v7 id"),
        snapshot_id: uuid::Uuid::now_v7().to_string(),
    };
    session
        .compact(
            config,
            config.cwd.as_deref().expect("a cwd"),
            &crate::extension::ExtensionData::new(&id),
            &orca_core::cancel::CancelToken::new(),
            |_| Ok(identity),
        )
        .expect("compacted");
}

/// Eight long turns, resumed with limits under which `/compact` keeps only
/// the last turn.
fn compactable_session() -> (Fixture, InteractiveSession, orca_core::config::RunConfig) {
    let mut fixture = Fixture::new();
    let long = "long words ".repeat(2000);
    for turn in 1..=8 {
        fixture.append_turn(
            &format!("prompt {turn} {long}"),
            &format!("reply {turn} {long}"),
        );
    }
    let (session, mut config) = resumed_session(&fixture);
    config.model_runtime.auto_compact_token_limit = Some(20_000);
    config.model_runtime.soft_compact_token_limit = Some(10_000);
    (fixture, session, config)
}

/// [`conversation_texts`], each cut to its first three words.
fn short_texts(conversation: &Conversation) -> Vec<String> {
    conversation_texts(conversation)
        .into_iter()
        .map(|text| text.split(' ').take(3).collect::<Vec<_>>().join(" "))
        .collect()
}

/// The [`short_texts`] of a resume of the conversation `fixture` saved.
fn loaded_texts(fixture: &Fixture) -> Vec<String> {
    let (session, _) = resumed_session(fixture);
    short_texts(session.conversation())
}

/// After `/compact`, Esc takes back the person's last message from the
/// compacted conversation, the one the model reads, and a load gives the
/// same. With no message of theirs left in it, Esc takes nothing back: it
/// never brings back what `/compact` removed.
#[test]
fn esc_after_compact_takes_back_the_message_in_the_compacted_conversation() {
    let (fixture, mut session, config) = compactable_session();
    compact(&mut session, &config);
    assert_eq!(
        short_texts(session.conversation()),
        ["user: prompt 8", "assistant: reply 8"]
    );

    let prompt = session.backtrack_last_user(&config).expect("Esc");
    assert!(
        prompt
            .as_deref()
            .is_some_and(|prompt| prompt.starts_with("prompt 8 ")),
        "{prompt:?}"
    );
    assert_eq!(short_texts(session.conversation()), Vec::<String>::new());
    assert_eq!(loaded_texts(&fixture), Vec::<String>::new());

    assert_eq!(session.backtrack_last_user(&config).expect("Esc"), None);
    assert_eq!(short_texts(session.conversation()), Vec::<String>::new());
    assert_eq!(loaded_texts(&fixture), Vec::<String>::new());
}

/// After `/compact`, the person's last message is a copy the compaction
/// kept, without an id. Esc is refused for a turn that runs in the
/// background only when that turn saved a message at or after the message
/// the copy is of, as without the compaction.
#[test]
fn esc_after_compact_is_refused_only_for_a_background_turn_it_would_cut() {
    use crate::rewind_background::{RewindTarget, cuts_saved};
    use std::collections::HashSet;

    let (fixture, mut session, config) = compactable_session();
    compact(&mut session, &config);
    let saved = crate::saved_view::read_saved_messages(&fixture.transcript).expect("saved");
    let turn_of = |prompt: &str| {
        saved
            .iter()
            .find(|saved| {
                matches!(&saved.message, Message::User { content, .. } if content.starts_with(prompt))
            })
            .and_then(|saved| saved.turn_id.clone())
            .expect("a turn")
    };
    let cuts = |prompt: &str| {
        cuts_saved(
            &fixture.transcript,
            &[HashSet::from([turn_of(prompt)])],
            RewindTarget::LastSentByPerson,
            RewindMode::Conversation,
        )
        .expect("the saved conversation")
    };
    assert!(!cuts("prompt 1 "), "a turn wholly before the message");
    assert!(cuts("prompt 8 "), "the turn of the message");
}

/// `/compact` keeps the last message without its id; `/rewind` lists it
/// once, by the id it was saved with, as the message its numbers count.
/// After Esc takes it back, `/rewind` no longer lists it and history search
/// no longer finds it, as without the compaction. Before, both still had it
/// as it was before the compaction.
#[test]
fn rewind_no_longer_lists_a_message_esc_took_back_after_compact() {
    use crate::thread_store::message_scan::{ReadBudget, SavedConversationReader, SavedRole};

    let (fixture, mut session, config) = compactable_session();
    let short = |prompts: Vec<String>| {
        prompts
            .iter()
            .map(|prompt| prompt.split(' ').take(2).collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
    };
    let searched = || {
        let mut budget = ReadBudget::new(u64::MAX);
        let said = SavedConversationReader::open(&fixture.transcript, &mut budget)
            .expect("the file")
            .messages(|message| (message.role == SavedRole::User).then(|| message.text.to_string()))
            .expect("the messages");
        short(said)
    };
    let prompts = |count: usize| {
        (1..=count)
            .map(|turn| format!("prompt {turn}"))
            .collect::<Vec<_>>()
    };
    compact(&mut session, &config);
    assert_eq!(short(rewind_list(&fixture)), prompts(8));
    let listed =
        crate::thread_store::read_effective_user_messages(&fixture.transcript).expect("the list");
    for message in &listed {
        let outcome = session
            .rewind_to_checkpoint(&config, &message.message_id, RewindMode::Conversation, true)
            .expect("dry run");
        assert_eq!(outcome.user_ordinal, message.ordinal, "{message:?}");
    }

    session.backtrack_last_user(&config).expect("Esc");

    assert_eq!(short(rewind_list(&fixture)), prompts(7));
    assert_eq!(searched(), prompts(7));
    let seventh = fixture.users()[6].0.clone();
    session
        .rewind_to_checkpoint(&config, &seventh, RewindMode::Conversation, false)
        .expect("rewind");
    let six_turns = (1..=6)
        .flat_map(|turn| {
            [
                format!("user: prompt {turn}"),
                format!("assistant: reply {turn}"),
            ]
        })
        .collect::<Vec<_>>();
    assert_eq!(short_texts(session.conversation()), six_turns);
    assert_eq!(loaded_texts(&fixture), six_turns);
}

/// `/rewind` to a message from before `/compact` brings back the
/// conversation as it stood before the compaction, cut at that message, and
/// a load gives the same; so do the next Esc and `/rewind`'s list.
#[test]
fn rewind_to_a_message_from_before_compact_brings_that_conversation_back() {
    let (fixture, mut session, config) = compactable_session();
    compact(&mut session, &config);
    let third = fixture.users()[2].0.clone();

    session
        .rewind_to_checkpoint(&config, &third, RewindMode::Conversation, false)
        .expect("rewind");
    let two_turns = [
        "user: prompt 1",
        "assistant: reply 1",
        "user: prompt 2",
        "assistant: reply 2",
    ];
    assert_eq!(short_texts(session.conversation()), two_turns);
    assert_eq!(loaded_texts(&fixture), two_turns);
    assert_eq!(
        rewind_list(&fixture)
            .iter()
            .map(|prompt| prompt.split(' ').take(2).collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>(),
        ["prompt 1", "prompt 2"]
    );

    session.backtrack_last_user(&config).expect("Esc");
    assert_eq!(
        short_texts(session.conversation()),
        ["user: prompt 1", "assistant: reply 1"]
    );
    assert_eq!(
        loaded_texts(&fixture),
        ["user: prompt 1", "assistant: reply 1"]
    );
}

/// A summary at a message from before `/compact` is refused, with a line
/// that says why and what to do instead: live, in a dry run and by
/// `risso rewind`. It would have lost the turns sent after the compaction,
/// as they are in neither what it keeps nor what it summarizes. The list
/// does not offer it for such a message, the one `/compact` kept included;
/// a message sent after the compaction can still be summarized.
#[test]
fn a_summary_at_a_message_from_before_compact_is_refused() {
    let (fixture, mut session, config) = compactable_session();
    compact(&mut session, &config);
    for turn in 9..=10 {
        live_turn(
            &mut session,
            vec![
                Message::user(format!("prompt {turn}")),
                reply(&format!("reply {turn}")),
            ],
        );
    }
    let users = fixture.users();
    assert_eq!(users.len(), 10, "{users:?}");
    let third = users[2].0.clone();
    let held = texts_and_summaries(session.conversation());
    let saved = std::fs::read_to_string(&fixture.transcript).expect("the saved file");

    for mode in [RewindMode::SummarizeUpTo, RewindMode::SummarizeFrom] {
        for dry_run in [true, false] {
            match session.rewind_to_checkpoint(&config, &third, mode, dry_run) {
                Ok(_) => panic!(
                    "{mode:?} at prompt 3 (dry run: {dry_run}) left {:?}",
                    texts_and_summaries(session.conversation())
                ),
                Err(error) => {
                    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
                    assert_eq!(error.to_string(), SUMMARY_BEFORE_COMPACTION, "{mode:?}");
                }
            }
        }
        let code = crate::command::rewind::run(crate::command::rewind::RewindCommandRequest {
            session: Some(fixture.session_id.clone()),
            last: false,
            at: Some(third.clone()),
            mode,
            dry_run: false,
            json: false,
            force: false,
            rollback: None,
            prune: false,
        });
        assert_eq!(code, 2, "risso rewind refuses {mode:?} at prompt 3");
    }
    assert_eq!(texts_and_summaries(session.conversation()), held);
    assert_eq!(
        std::fs::read_to_string(&fixture.transcript).expect("the saved file"),
        saved,
        "nothing was saved"
    );

    let offered = crate::rewind::checkpoint_views(&fixture.transcript)
        .expect("checkpoints")
        .into_iter()
        .map(|view| !view.before_compaction)
        .collect::<Vec<_>>();
    assert_eq!(
        offered,
        [
            false, false, false, false, false, false, false, false, true, true
        ],
        "summaries are offered at prompts 9 and 10 only"
    );
    for mode in [RewindMode::SummarizeUpTo, RewindMode::SummarizeFrom] {
        session
            .rewind_to_checkpoint(&config, &users[8].0, mode, true)
            .expect("a summary at a message sent after the compaction");
    }
}

/// What a summary at a message from before a compaction is refused with.
const SUMMARY_BEFORE_COMPACTION: &str = "This message is from before the conversation was \
    compacted. A summary here would lose what came after the compaction. Rewind the \
    conversation to this message instead, or summarize at a message sent after the compaction.";

/// The prompts, replies and summaries of `conversation`, each prompt and
/// reply cut to its first three words.
fn texts_and_summaries(conversation: &Conversation) -> Vec<String> {
    conversation
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::System { pinned: true, .. } => Some("summary".to_string()),
            Message::User { content, .. } => Some(format!("user: {content}")),
            Message::Assistant { content, .. } => Some(format!(
                "assistant: {}",
                content.as_deref().unwrap_or_default()
            )),
            _ => None,
        })
        .map(|text| text.split(' ').take(3).collect::<Vec<_>>().join(" "))
        .collect()
}

/// After `/rewind` summarizes part of the conversation, `Esc` and
/// `/rewind` cut it where the live conversation has the message, and a load
/// gives the same, summary included: for both summaries, step after step,
/// and after `/compact`, at a message sent after it.
#[test]
fn a_cut_after_a_summary_keeps_what_the_live_conversation_keeps() {
    for compacted in [false, true] {
        for mode in [RewindMode::SummarizeUpTo, RewindMode::SummarizeFrom] {
            let case = format!("{mode:?}, after /compact: {compacted}");
            // The conversation, and its first turn the model still reads:
            // the summary is made at the third.
            let (fixture, mut session, config, first) = if compacted {
                let (fixture, mut session, config) = compactable_session();
                compact(&mut session, &config);
                for turn in 9..=12 {
                    live_turn(
                        &mut session,
                        vec![
                            Message::user(format!("prompt {turn}")),
                            reply(&format!("reply {turn}")),
                        ],
                    );
                }
                (fixture, session, config, 8)
            } else {
                let mut fixture = Fixture::new();
                for turn in 1..=4 {
                    fixture.append_turn(&format!("prompt {turn}"), &format!("reply {turn}"));
                }
                let (session, config) = resumed_session(&fixture);
                (fixture, session, config, 1)
            };
            let agree = |session: &InteractiveSession, step: &str| {
                let live = texts_and_summaries(session.conversation());
                let (loaded, _) = resumed_session(&fixture);
                assert_eq!(
                    live,
                    texts_and_summaries(loaded.conversation()),
                    "{case}, after {step}: live, then loaded"
                );
                live
            };
            let turns = |range: std::ops::RangeInclusive<usize>| {
                range
                    .flat_map(|turn| {
                        [
                            format!("user: prompt {turn}"),
                            format!("assistant: reply {turn}"),
                        ]
                    })
                    .collect::<Vec<_>>()
            };
            let third = fixture
                .users()
                .into_iter()
                .find(|(_, prompt)| *prompt == format!("prompt {}", first + 2))
                .expect("the third message")
                .0;
            session
                .rewind_to_checkpoint(&config, &third, mode, false)
                .expect("summary");
            let summarized = agree(&session, "the summary");
            let tail = turns(first + 2..=first + 3 + usize::from(compacted));
            let head = turns(first..=first + 1);
            match mode {
                RewindMode::SummarizeUpTo => {
                    assert_eq!(summarized[0], "summary", "{case}");
                    assert_eq!(summarized[1..], tail, "{case}");
                }
                _ => {
                    assert_eq!(summarized[..4], head, "{case}");
                    assert_eq!(summarized[4..], ["summary"], "{case}");
                }
            }

            session.backtrack_last_user(&config).expect("Esc");
            let after_esc = agree(&session, "Esc");
            match mode {
                RewindMode::SummarizeUpTo => {
                    assert_eq!(after_esc[0], "summary", "{case}");
                    assert_eq!(after_esc[1..], tail[..tail.len() - 2], "{case}");
                }
                _ => assert_eq!(after_esc, head[..2], "{case}"),
            }
            session.backtrack_last_user(&config).expect("Esc");
            agree(&session, "a second Esc");

            let mut step = 0;
            while let Some(message_id) = fixture.users().last().map(|user| user.0.clone()) {
                step += 1;
                session
                    .rewind_to_checkpoint(&config, &message_id, RewindMode::Conversation, false)
                    .expect("rewind");
                agree(&session, &format!("/rewind {step}"));
                assert!(step < 10, "{case}: /rewind keeps listing messages");
            }
        }
    }
}

/// A fork of the conversation `fixture` saved, and the run config it was
/// made with.
fn forked_session(fixture: &Fixture) -> (InteractiveSession, orca_core::config::RunConfig) {
    let transcript = load_session(&fixture.session_id).expect("transcript");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(fixture.cwd().to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Fork(fixture.session_id.clone());
    let session = InteractiveSession::new_with_preloaded(&config, "rewind fork", Some(transcript))
        .expect("forked session");
    (session, config)
}

/// The rolling summary the conversation `session` holds.
fn held_summary(session: &InteractiveSession) -> Option<String> {
    session
        .conversation()
        .summary
        .latest_rolling()
        .map(str::to_owned)
}

/// The saved conversation `session_id` resumed, or resumed at the message
/// `at`, with its run config.
fn resumed_at(
    session_id: &str,
    cwd: &Path,
    at: Option<&str>,
) -> (InteractiveSession, orca_core::config::RunConfig) {
    use orca_core::config::HistoryMode;
    let transcript = load_session(session_id).expect("transcript");
    let config = orca_core::config::RunConfig {
        cwd: Some(cwd.to_path_buf()),
        history_mode: match at {
            Some(at) => HistoryMode::ResumeAt {
                selector: session_id.to_string(),
                resume_at: at.to_string(),
            },
            None => HistoryMode::Resume(session_id.to_string()),
        },
        ..Default::default()
    };
    let session = InteractiveSession::new_with_preloaded(&config, "resumed", Some(transcript))
        .expect("resumed session");
    (session, config)
}

/// A fork of the conversation `fixture` saved, as earlier versions saved
/// it: the inherited summary after the copied messages, with counts that
/// count them.
fn fork_saved_earlier(fixture: &Fixture) -> (String, PathBuf) {
    let (fork, _) = forked_session(fixture);
    let fork_id = fork.session_id().expect("a saved fork").to_string();
    let path = fork.writer_path().expect("a saved fork").to_path_buf();
    drop(fork);
    let mut records = std::fs::read_to_string(&path)
        .expect("the fork")
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("a record"))
        .collect::<Vec<_>>();
    let at = records
        .iter()
        .position(|record| record["type"] == "context.summary")
        .expect("the inherited summary");
    let mut summary = records.remove(at);
    let is_message = |record: &serde_json::Value| record["type"] == "conversation.message";
    let copied = records.iter().filter(|record| is_message(record)).count();
    summary["before_messages"] = copied.into();
    summary["after_messages"] = copied.into();
    let last = records
        .iter()
        .rposition(is_message)
        .expect("copied messages");
    records.insert(last + 1, summary);
    let text = records
        .iter()
        .map(|record| format!("{record}\n"))
        .collect::<String>();
    std::fs::write(&path, text).expect("the fork saved as before");
    (fork_id, path)
}

/// A fork of a compacted conversation keeps the compaction's summary when
/// `Esc` or `/rewind` takes back a message it copied, live and loaded, as
/// the conversation it was forked from does; so does a resume at a copied
/// message. For a fork made now, and for one an earlier version saved.
#[test]
fn a_fork_of_a_compacted_conversation_keeps_its_summary() {
    let (fixture, mut parent, config) = compactable_session();
    compact(&mut parent, &config);
    let summary = held_summary(&parent).expect("/compact summarized");

    for earlier in [false, true] {
        for esc in [true, false] {
            let case = format!(
                "{}, {}",
                if earlier {
                    "a fork saved earlier"
                } else {
                    "a fork made now"
                },
                if esc { "Esc" } else { "/rewind" }
            );
            let (fork_id, fork_path, mut fork, fork_config) = if earlier {
                let (fork_id, fork_path) = fork_saved_earlier(&fixture);
                let (fork, fork_config) = resumed_at(&fork_id, fixture.cwd(), None);
                (fork_id, fork_path, fork, fork_config)
            } else {
                let (fork, fork_config) = forked_session(&fixture);
                let fork_id = fork.session_id().expect("a saved fork").to_string();
                let path = fork.writer_path().expect("a saved fork").to_path_buf();
                (fork_id, path, fork, fork_config)
            };
            let copied = read_effective_user_messages(&fork_path).expect("listed");
            let last = copied.last().expect("a copied message").message_id.clone();
            assert_eq!(held_summary(&fork), Some(summary.clone()), "{case}: opened");
            let (at_copied, _) = resumed_at(&fork_id, fixture.cwd(), Some(&last));
            assert_eq!(
                held_summary(&at_copied),
                Some(summary.clone()),
                "{case}: a resume at a copied message"
            );
            drop(at_copied);

            if esc {
                fork.backtrack_last_user(&fork_config).expect("Esc");
            } else {
                fork.rewind_to_checkpoint(&fork_config, &last, RewindMode::Conversation, false)
                    .expect("rewind");
            }
            assert_eq!(held_summary(&fork), Some(summary.clone()), "{case}: live");
            drop(fork);
            let (loaded, _) = resumed_at(&fork_id, fixture.cwd(), None);
            assert_eq!(
                held_summary(&loaded),
                Some(summary.clone()),
                "{case}: loaded"
            );
        }
    }

    parent
        .backtrack_last_user(&config)
        .expect("Esc in the parent");
    assert_eq!(
        held_summary(&parent),
        Some(summary.clone()),
        "the parent, live"
    );
    drop(parent);
    let (loaded, _) = resumed_session(&fixture);
    assert_eq!(held_summary(&loaded), Some(summary), "the parent, loaded");
}

/// A fork's first turn in plan mode saves the note of the switch before its
/// prompt. After `/compact`, a reopened fork still finds where its own turns
/// begin, so what it took over comes before them.
#[test]
fn a_reopened_fork_finds_its_first_turn_after_plan_mode_and_compact() {
    use orca_core::approval_types::ApprovalMode;

    let (fixture, parent, _) = compactable_session();
    drop(parent);
    let (mut fork, mut fork_config) = forked_session(&fixture);
    fork_config.model_runtime.auto_compact_token_limit = Some(20_000);
    fork_config.model_runtime.soft_compact_token_limit = Some(10_000);
    let note = crate::agent_common::plan_mode_switch_note(fork.conversation(), ApprovalMode::Plan)
        .expect("a switch into plan mode");
    live_turn(
        &mut fork,
        vec![
            Message::pinned_system(note),
            Message::user("prompt 9".to_string()),
            reply("reply 9"),
        ],
    );
    let path = fork.writer_path().expect("a saved fork").to_path_buf();
    let own_turn = crate::saved_view::read_saved_messages(&path)
        .expect("the saved messages")
        .last()
        .and_then(|message| message.turn_id.clone())
        .expect("the fork's turn");
    compact(&mut fork, &fork_config);
    let fork_id = fork.session_id().expect("a saved fork").to_string();
    drop(fork);

    let transcript = load_session(&fork_id).expect("the fork reopened");
    let earlier =
        crate::saved_view::read_conversation_before_turns(&transcript, |turn| *turn == own_turn)
            .expect("the saved conversation")
            .expect("what the fork took over");
    let words = |text: &str| text.split(' ').take(2).collect::<Vec<_>>().join(" ");
    let drawn = earlier
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::User { content, .. } => Some(words(content)),
            Message::Assistant {
                content: Some(content),
                ..
            } => Some(words(content)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let took_over = (1..=8)
        .flat_map(|turn| [format!("prompt {turn}"), format!("reply {turn}")])
        .collect::<Vec<_>>();
    assert_eq!(drawn, took_over);
}

/// The [`short_texts`] of a resume of the saved conversation `session_id`.
fn loaded_texts_of(session_id: &str, cwd: &Path) -> Vec<String> {
    let transcript = load_session(session_id).expect("transcript");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(cwd.to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Resume(session_id.to_string());
    let session = InteractiveSession::new_with_preloaded(&config, "rewind fork", Some(transcript))
        .expect("resumed session");
    short_texts(session.conversation())
}

/// A fork's messages can be taken back at once, before a new message is
/// sent: `/rewind` lists them, and `Esc` and `/rewind` cut the fork, live
/// and when it is loaded. The conversation it was forked from stays whole.
#[test]
fn esc_and_rewind_work_in_a_fork_at_once() {
    let mut fixture = Fixture::new();
    for turn in 1..=3 {
        fixture.append_turn(&format!("prompt {turn}"), &format!("reply {turn}"));
    }
    let (mut fork, config) = forked_session(&fixture);
    let fork_id = fork.session_id().expect("a saved fork").to_string();
    let fork_path = fork.writer_path().expect("a saved fork").to_path_buf();
    let listed = || {
        read_effective_user_messages(&fork_path)
            .expect("listed messages")
            .into_iter()
            .map(|message| (message.message_id, message.prompt))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        listed()
            .into_iter()
            .map(|(_, prompt)| prompt)
            .collect::<Vec<_>>(),
        ["prompt 1", "prompt 2", "prompt 3"]
    );

    let prompt = fork.backtrack_last_user(&config).expect("Esc");
    assert_eq!(prompt.as_deref(), Some("prompt 3"));
    let two_turns = [
        "user: prompt 1",
        "assistant: reply 1",
        "user: prompt 2",
        "assistant: reply 2",
    ];
    assert_eq!(short_texts(fork.conversation()), two_turns);
    assert_eq!(loaded_texts_of(&fork_id, fixture.cwd()), two_turns);

    let second = listed()[1].0.clone();
    fork.rewind_to_checkpoint(&config, &second, RewindMode::Conversation, false)
        .expect("rewind");
    assert_eq!(
        short_texts(fork.conversation()),
        ["user: prompt 1", "assistant: reply 1"]
    );
    assert_eq!(
        loaded_texts_of(&fork_id, fixture.cwd()),
        ["user: prompt 1", "assistant: reply 1"]
    );
    assert_eq!(loaded_texts(&fixture).len(), 6);
}

/// The turn the saved conversation at `path` saved the message `text` in.
fn saved_turn_of(path: &Path, text: &str) -> TurnId {
    std::fs::read_to_string(path)
        .expect("the saved conversation")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|record| {
            record["type"] == "conversation.message" && record["message"]["content"] == text
        })
        .and_then(|record| serde_json::from_value(record["turn_id"].clone()).ok())
        .unwrap_or_else(|| panic!("no turn saved for {text:?}"))
}

/// In a fork, the rule a rewind leaves numbers the message as `/rewind`
/// lists it, and Esc and `/rewind` name the turns of the copied messages
/// they remove, as the fork saved them, so that their rows go too.
#[test]
fn a_rewind_in_a_fork_names_the_turns_of_the_copied_messages_it_removes() {
    let mut fixture = Fixture::new();
    for turn in 1..=2 {
        fixture.append_turn(&format!("prompt {turn}"), &format!("reply {turn}"));
    }
    let (mut fork, _) = forked_session(&fixture);
    let fork_id = fork.session_id().expect("a saved fork").to_string();
    let fork_path = fork.writer_path().expect("a saved fork").to_path_buf();
    let writer = fork.writer_mut().expect("a saved fork");
    for turn in 3..=4 {
        writer.enter_turn(TurnId::new());
        for message in [
            Message::user(format!("prompt {turn}")),
            Message::Assistant {
                cut_short: None,
                content: Some(format!("reply {turn}")),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
            },
        ] {
            writer.append_message(&message).expect("saved");
        }
    }
    drop(fork);
    let transcript = load_session(&fork_id).expect("the fork");
    let mut config = orca_core::config::RunConfig::default();
    config.cwd = Some(fixture.cwd().to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Resume(fork_id.clone());
    let mut fork = InteractiveSession::new_with_preloaded(&config, "rewind fork", Some(transcript))
        .expect("the fork resumed");

    let listed = read_effective_user_messages(&fork_path).expect("listed messages");
    assert_eq!(
        listed
            .iter()
            .map(|message| message.prompt.as_str())
            .collect::<Vec<_>>(),
        ["prompt 1", "prompt 2", "prompt 3", "prompt 4"]
    );
    for message in &listed {
        let outcome = fork
            .rewind_to_checkpoint(&config, &message.message_id, RewindMode::Conversation, true)
            .expect("a dry run");
        assert_eq!(
            outcome.user_ordinal, message.ordinal,
            "the rule numbers {:?} as /rewind lists it",
            message.prompt
        );
    }

    assert_eq!(
        fork.backtrack_last_user(&config).expect("Esc").as_deref(),
        Some("prompt 4")
    );
    let rewound = crate::thread_store::read_rewound_turns(&fork_path).expect("rewound turns");
    assert_eq!(
        rewound.removed,
        [saved_turn_of(&fork_path, "prompt 4")].into()
    );

    let outcome = fork
        .rewind_to_checkpoint(
            &config,
            &listed[1].message_id,
            RewindMode::Conversation,
            false,
        )
        .expect("rewind to the second message, which the fork copied");
    assert_eq!(outcome.user_ordinal, 1, "the rule says #2");
    let rewound = crate::thread_store::read_rewound_turns(&fork_path).expect("rewound turns");
    assert_eq!(
        rewound.removed,
        ["prompt 2", "prompt 3", "prompt 4"]
            .map(|text| saved_turn_of(&fork_path, text))
            .into(),
        "the copied second message's turn goes, the first one's stays"
    );
    assert!(rewound.cut_inside.is_empty(), "{rewound:?}");
}

/// The turns a reopened conversation shows for the saved conversation
/// `session_id`: each turn's item types, in order.
fn shown_turns(session_id: &str) -> Vec<Vec<String>> {
    use crate::thread_store::{JsonlThreadStore, SortDirection, ThreadStore, TurnItemsView};

    JsonlThreadStore::new()
        .list_thread_turns(
            session_id,
            None,
            usize::MAX,
            SortDirection::Asc,
            TurnItemsView::Full,
        )
        .expect("turns")
        .data
        .into_iter()
        .map(|turn| {
            turn.items
                .iter()
                .map(|item| {
                    let kind = item.get("role").unwrap_or(&item["type"]);
                    kind.as_str().unwrap_or_default().to_string()
                })
                .collect()
        })
        .collect()
}

/// A fork's copied messages keep their turns: a message sent while a tool
/// ran stays in the turn of its tool call, and the result with its call, so
/// the fork shows the turns its parent shows and lists the same messages.
#[test]
fn a_fork_keeps_the_turns_of_its_parent() {
    use orca_core::conversation::{RawToolCall, UserOrigin};

    let mut fixture = Fixture::new();
    fixture.append_turn("prompt 1", "reply 1");
    fixture.writer.enter_turn(TurnId::new());
    for message in [
        Message::user("prompt 2".to_string()),
        Message::Assistant {
            cut_short: None,
            content: None,
            reasoning_content: None,
            tool_calls: vec![RawToolCall {
                id: "read".into(),
                function_name: "read_file".into(),
                arguments: "{}".into(),
            }],
            pinned: false,
        },
        Message::user("also this".to_string()).with_user_origin(UserOrigin::Steer),
        Message::Tool {
            tool_call_id: "read".into(),
            content: "contents".into(),
            images: Vec::new(),
            terminal: None,
            pinned: false,
        },
        Message::Assistant {
            cut_short: None,
            content: Some("reply 2".into()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            pinned: false,
        },
    ] {
        fixture.writer.append_message(&message).expect("message");
    }
    fixture.append_turn("prompt 3", "reply 3");

    let (fork, _config) = forked_session(&fixture);
    let fork_id = fork.session_id().expect("a saved fork").to_string();
    let fork_path = fork.writer_path().expect("a saved fork").to_path_buf();
    let parent_turns = shown_turns(&fixture.session_id);
    assert_eq!(parent_turns.len(), 3);
    assert_eq!(shown_turns(&fork_id), parent_turns);
    let prompts = |path: &Path| {
        read_effective_user_messages(path)
            .expect("listed messages")
            .into_iter()
            .map(|message| message.prompt)
            .collect::<Vec<_>>()
    };
    assert_eq!(prompts(&fork_path), prompts(&fixture.transcript));
}

/// A turn this session runs: saved as the runtime saves it, and held in
/// memory as it ran, with what saving leaves out.
fn live_turn(session: &mut InteractiveSession, messages: Vec<Message>) {
    let writer = session.writer_mut().expect("a saved session");
    writer.enter_turn(TurnId::new());
    for message in &messages {
        writer.append_message(message).expect("saved");
    }
    session.conversation_mut().messages.extend(messages);
}

/// A reply that calls the tool `name` once, as `id`.
fn calling(id: &str, name: &str, arguments: &str) -> Message {
    Message::Assistant {
        cut_short: None,
        content: None,
        reasoning_content: None,
        tool_calls: vec![orca_core::conversation::RawToolCall {
            id: id.into(),
            function_name: name.into(),
            arguments: arguments.into(),
        }],
        pinned: false,
    }
}

/// The result of the tool call `id`.
fn result_of(id: &str, content: &str) -> Message {
    Message::Tool {
        tool_call_id: id.into(),
        content: content.into(),
        images: Vec::new(),
        terminal: None,
        pinned: false,
    }
}

/// A reply with `text` and no tool call.
fn reply(text: &str) -> Message {
    Message::Assistant {
        cut_short: None,
        content: Some(text.into()),
        reasoning_content: None,
        tool_calls: Vec::new(),
        pinned: false,
    }
}

/// An `update_plan` call with one step in progress, its result, and the
/// plan context it gives the model.
fn plan_update(id: &str, step: &str) -> (Message, Message, String) {
    let arguments = format!(r#"{{"plan":[{{"step":"{step}","status":"in_progress"}}]}}"#);
    let update = orca_tools::update_plan::parse_args(&ToolRequest {
        id: id.into(),
        name: ToolName::UpdatePlan,
        action: ActionKind::Read,
        target: None,
        raw_arguments: Some(arguments.clone()),
    })
    .expect("a plan");
    (
        calling(id, "update_plan", &arguments),
        result_of(id, "Plan updated."),
        orca_tools::update_plan::format_context_message(&update),
    )
}

/// The plan context the model reads.
fn plan_context(conversation: &Conversation) -> Option<String> {
    conversation
        .internal_context
        .get(orca_core::conversation::PLAN_CONTEXT_FRAGMENT_ID)
        .map(|fragment| fragment.content.clone())
}

/// `Esc` and `/rewind` cut the conversation in memory where the file cuts
/// it, so what only memory holds stays with the kept turns: a prompt with
/// something that looks like a secret, as typed, for the model and for the
/// input; a tool's image; the plan a kept turn made; the goal's and MCP's
/// context. What a removed turn brought goes with it: its plan, its image
/// and what it read from outside. A load gives the same messages.
#[test]
fn a_cut_keeps_what_memory_holds_of_the_kept_turns() {
    use orca_core::conversation::{ImageDetail, ImageInput, ImageSource};
    use orca_core::external_content::{ExternalSource, mark};

    let mut fixture = Fixture::new();
    fixture.append_turn("prompt 1", "reply 1");
    let (mut session, config) = resumed_session(&fixture);
    let token = format!("ghp_{}", "Ab1".repeat(12));
    let second = format!("prompt 2 deploys with {token}");
    let third = format!("prompt 3 deploys again with {token}");
    let (plan_2_call, plan_2_result, plan_2) = plan_update("plan-2", "Look around");
    let (plan_3_call, plan_3_result, plan_3) = plan_update("plan-3", "Fix it");
    let shot = Message::Tool {
        tool_call_id: "shot".into(),
        content: "screenshot taken".into(),
        images: vec![ImageInput {
            source: ImageSource::Base64 {
                media_type: "image/png".into(),
                data: "iVBORw0KGgo=".into(),
            },
            detail: ImageDetail::High,
        }],
        terminal: None,
        pinned: false,
    };
    live_turn(
        &mut session,
        vec![
            Message::user(second.clone()),
            plan_2_call,
            plan_2_result,
            calling("shot", "screenshot", "{}"),
            shot,
            reply("reply 2"),
        ],
    );
    session
        .conversation_mut()
        .replace_plan_state(plan_2.clone());
    let page = ExternalSource::new("web_fetch", Some("https://example.com/page"));
    live_turn(
        &mut session,
        vec![
            Message::user(third.clone()),
            plan_3_call,
            plan_3_result,
            calling("fetch", "web_fetch", "{}"),
            result_of("fetch", &mark(&page, "Page.")),
            reply("reply 3"),
        ],
    );
    let conversation = session.conversation_mut();
    conversation.replace_plan_state(plan_3);
    conversation.note_external_read(&page);
    conversation.replace_goal_state(Some("Ship the fix.".into()));
    conversation.mcp_instructions = vec![("docs".into(), "Search the docs first.".into())];
    let has_goal = |conversation: &Conversation| {
        conversation
            .internal_context
            .get(orca_core::conversation::GOAL_CONTEXT_FRAGMENT_ID)
            .is_some()
    };
    let images = |conversation: &Conversation| {
        conversation
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::Tool {
                    images, content, ..
                } if !images.is_empty() => Some(content.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let prompt = session.backtrack_last_user(&config).expect("Esc");
    assert_eq!(prompt.as_deref(), Some(third.as_str()), "the input");
    let conversation = session.conversation();
    assert!(
        conversation
            .messages
            .iter()
            .any(|message| matches!(message, Message::User { content, .. } if *content == second)),
        "the model reads the kept prompt as typed"
    );
    assert_eq!(images(conversation), ["screenshot taken"]);
    assert_eq!(plan_context(conversation), Some(plan_2));
    assert!(has_goal(conversation));
    assert_eq!(conversation.mcp_instructions.len(), 1);
    assert!(conversation.external_reads().is_empty());
    assert_eq!(short_texts(conversation), loaded_texts(&fixture));

    let target = fixture.users()[1].0.clone();
    let outcome = session
        .rewind_to_checkpoint(&config, &target, RewindMode::Conversation, false)
        .expect("rewind");
    assert_eq!(
        outcome.prompt.as_deref(),
        Some(second.as_str()),
        "the input"
    );
    let conversation = session.conversation();
    assert_eq!(
        plan_context(conversation),
        None,
        "the plan went with its turn"
    );
    assert!(images(conversation).is_empty());
    assert!(has_goal(conversation));
    assert_eq!(conversation.mcp_instructions.len(), 1);
    assert_eq!(
        short_texts(conversation),
        ["user: prompt 1", "assistant: reply 1"]
    );
    assert_eq!(loaded_texts(&fixture), short_texts(conversation));
}

/// An `update_plan` call that failed, with a plan that reads well, and its
/// result.
fn failed_plan_update(id: &str, step: &str) -> (Message, Message) {
    let arguments = format!(r#"{{"plan":[{{"step":"{step}","status":"in_progress"}}]}}"#);
    let request = ToolRequest {
        id: id.into(),
        name: ToolName::UpdatePlan,
        action: ActionKind::Read,
        target: None,
        raw_arguments: Some(arguments.clone()),
    };
    let failed = orca_core::tool_types::ToolResult::failed(&request, "cancelled", None);
    (
        calling(id, "update_plan", &arguments),
        Message::Tool {
            tool_call_id: id.into(),
            content: "ERROR: cancelled".into(),
            images: Vec::new(),
            terminal: Some(failed.terminal().clone()),
            pinned: false,
        },
    )
}

/// A failed `update_plan` call made no plan: a cut that removes one keeps
/// the plan there was, and one that keeps one does not read its plan.
#[test]
fn a_failed_plan_update_is_no_plan() {
    let mut fixture = Fixture::new();
    fixture.append_turn("prompt 1", "reply 1");
    let (mut session, config) = resumed_session(&fixture);
    let (made_call, made_result, made) = plan_update("plan-2", "Look around");
    live_turn(
        &mut session,
        vec![
            Message::user("prompt 2".to_string()),
            made_call,
            made_result,
            reply("reply 2"),
        ],
    );
    session.conversation_mut().replace_plan_state(made.clone());
    let (failed_call, failed_result) = failed_plan_update("plan-3", "Never made");
    live_turn(
        &mut session,
        vec![
            Message::user("prompt 3".to_string()),
            failed_call,
            failed_result,
            reply("reply 3"),
        ],
    );
    let (later_call, later_result, later) = plan_update("plan-4", "Fix it");
    live_turn(
        &mut session,
        vec![
            Message::user("prompt 4".to_string()),
            later_call,
            later_result,
            reply("reply 4"),
        ],
    );
    session.conversation_mut().replace_plan_state(later);

    session.backtrack_last_user(&config).expect("Esc");
    assert_eq!(
        plan_context(session.conversation()),
        Some(made.clone()),
        "the kept failed call made no plan"
    );
    session.backtrack_last_user(&config).expect("Esc");
    assert_eq!(
        plan_context(session.conversation()),
        Some(made),
        "the removed failed call made no plan"
    );
}

/// When a compaction took the `update_plan` call that made the plan out of
/// the conversation, a cut that keeps no such call keeps the plan as it is,
/// as the plan from before the removed turn is not known: the model went on
/// with a plan after the compaction. A removed turn whose call failed made
/// no plan, so the plan is the one from before it.
#[test]
fn a_cut_after_a_compaction_keeps_the_plan() {
    let long = "long words ".repeat(2000);
    for removed_call in ["failed", "made"] {
        let (fixture, mut session, config) = compactable_session();
        let (made_call, made_result, made) = plan_update("plan-9", "Look around");
        live_turn(
            &mut session,
            vec![
                Message::user(format!("prompt 9 {long}")),
                made_call,
                made_result,
                reply(&format!("reply 9 {long}")),
            ],
        );
        session.conversation_mut().replace_plan_state(made.clone());
        live_turn(
            &mut session,
            vec![
                Message::user(format!("prompt 10 {long}")),
                reply(&format!("reply 10 {long}")),
            ],
        );
        compact(&mut session, &config);
        let calls = |conversation: &Conversation| {
            conversation
                .messages
                .iter()
                .filter(|message| {
                    matches!(message, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty())
                })
                .count()
        };
        assert_eq!(
            calls(session.conversation()),
            0,
            "the compaction took the call"
        );
        assert_eq!(plan_context(session.conversation()), Some(made.clone()));
        let (call, result, plan) = match removed_call {
            "failed" => {
                let (call, result) = failed_plan_update("plan-11", "Never made");
                (call, result, made.clone())
            }
            _ => plan_update("plan-11", "Fix it"),
        };
        live_turn(
            &mut session,
            vec![
                Message::user("prompt 11".to_string()),
                call,
                result,
                reply("reply 11"),
            ],
        );
        session.conversation_mut().replace_plan_state(plan.clone());

        let prompt = session.backtrack_last_user(&config).expect("Esc");
        assert_eq!(prompt.as_deref(), Some("prompt 11"), "{removed_call}");
        assert_eq!(
            plan_context(session.conversation()),
            Some(plan),
            "{removed_call}"
        );
        drop(fixture);
    }
}

/// The notes of a switch into and out of plan mode are pinned, but stand
/// for no summary: Esc of a later turn that made the plan removes it, as a
/// reload has none.
#[test]
fn a_plan_mode_note_stands_for_no_summary() {
    use orca_core::approval_types::ApprovalMode;

    let mut fixture = Fixture::new();
    fixture.append_turn("prompt 1", "reply 1");
    let (mut session, config) = resumed_session(&fixture);
    for (turn, mode) in [(2, ApprovalMode::Plan), (3, ApprovalMode::AutoEdit)] {
        let note = crate::agent_common::plan_mode_switch_note(session.conversation(), mode)
            .expect("a switch of plan mode");
        live_turn(
            &mut session,
            vec![
                Message::pinned_system(note),
                Message::user(format!("prompt {turn}")),
                reply(&format!("reply {turn}")),
            ],
        );
    }
    let (call, result, plan) = plan_update("plan-4", "Fix it");
    live_turn(
        &mut session,
        vec![
            Message::user("prompt 4".to_string()),
            call,
            result,
            reply("reply 4"),
        ],
    );
    session.conversation_mut().replace_plan_state(plan);

    let prompt = session.backtrack_last_user(&config).expect("Esc");
    assert_eq!(prompt.as_deref(), Some("prompt 4"));
    assert_eq!(
        plan_context(session.conversation()),
        None,
        "the plan went with its turn"
    );
    let (loaded, _) = resumed_session(&fixture);
    assert_eq!(plan_context(loaded.conversation()), None, "a reload");
}

/// What a hook adds to a conversation is pinned too, but stands for no
/// summary: Esc of a later turn that made the plan removes it, as a reload
/// has none.
#[test]
fn what_a_hook_added_stands_for_no_summary() {
    let mut fixture = Fixture::new();
    fixture.append_turn("prompt 1", "reply 1");
    let (mut session, config) = resumed_session(&fixture);
    let outcome = crate::hooks::HookOutcome {
        injected_context: vec!["The build is green.".to_string()],
        ..Default::default()
    };
    let added = crate::hooks::conversation_with_hook_context(&Conversation::new(), &outcome)
        .messages
        .pop()
        .expect("the hook's context");
    live_turn(
        &mut session,
        vec![
            added,
            Message::user("prompt 2".to_string()),
            reply("reply 2"),
        ],
    );
    let (call, result, plan) = plan_update("plan-3", "Fix it");
    live_turn(
        &mut session,
        vec![
            Message::user("prompt 3".to_string()),
            call,
            result,
            reply("reply 3"),
        ],
    );
    session.conversation_mut().replace_plan_state(plan);

    let prompt = session.backtrack_last_user(&config).expect("Esc");
    assert_eq!(prompt.as_deref(), Some("prompt 3"));
    assert_eq!(
        plan_context(session.conversation()),
        None,
        "the plan went with its turn"
    );
    let (loaded, _) = resumed_session(&fixture);
    assert_eq!(plan_context(loaded.conversation()), None, "a reload");
}

/// When the conversation in memory does not hold what the file holds before
/// the cut, a cut rebuilds the conversation from the file, as a load does.
#[test]
fn a_cut_rebuilds_from_the_file_when_memory_differs() {
    let mut fixture = Fixture::new();
    for turn in 1..=3 {
        fixture.append_turn(&format!("prompt {turn}"), &format!("reply {turn}"));
    }
    let (mut session, config) = resumed_session(&fixture);
    for message in &mut session.conversation_mut().messages {
        if let Message::Assistant {
            content: Some(content),
            ..
        } = message
            && content == "reply 1"
        {
            *content = "a reply only memory holds".into();
        }
    }
    let prompt = session.backtrack_last_user(&config).expect("Esc");
    assert_eq!(prompt.as_deref(), Some("prompt 3"));
    assert_eq!(
        short_texts(session.conversation()),
        [
            "user: prompt 1",
            "assistant: reply 1",
            "user: prompt 2",
            "assistant: reply 2"
        ]
    );
    assert_eq!(loaded_texts(&fixture), short_texts(session.conversation()));
}

/// "Summarize up to" a message summarizes the conversation before it, not
/// Risso's own instructions: a conversation saves its system prompt first,
/// and the summary leaves it out. Before, the summarizer got the system
/// prompt with the rest, and with the mock provider gave no summary.
#[test]
fn summarize_up_to_leaves_out_the_saved_system_prompt() {
    use crate::controller::{ThreadTurnExecutor, ThreadTurnRequest};

    let home = tempfile::tempdir().expect("a Risso home");
    let _home_guard = redirect_test_orca_home(home.path());
    let cwd = tempfile::tempdir().expect("a workspace");
    let mut config = orca_core::config::RunConfig {
        provider: orca_core::config::ProviderKind::Mock,
        ..orca_core::config::RunConfig::default()
    };
    config.cwd = Some(cwd.path().to_path_buf());
    config.history_mode = orca_core::config::HistoryMode::Record;
    let mut session =
        InteractiveSession::new_with_preloaded(&config, "summarize", None).expect("a session");
    let mut lifecycle = crate::runtime_lifecycle::RuntimeSessionLifecycle::new("summarize");
    for prompt in ["first prompt", "second prompt", "third prompt"] {
        ThreadTurnExecutor::new(&config, &mut session, &mut lifecycle)
            .run_request(&ThreadTurnRequest::new(prompt), std::io::sink())
            .expect("the turn ran");
    }
    let path = session
        .writer_path()
        .expect("a saved session")
        .to_path_buf();
    let saved = load_session(session.session_id().expect("an id")).expect("the file");
    assert!(
        saved.messages[0].system_prompt_record().is_some(),
        "the file starts with the saved system prompt"
    );
    let third = read_effective_user_messages(&path).expect("the list")[2]
        .message_id
        .clone();

    session
        .rewind_to_checkpoint(&config, &third, RewindMode::SummarizeUpTo, false)
        .expect("summarize up to the third prompt");

    let texts = texts_and_summaries(session.conversation());
    assert_eq!(texts[0], "summary", "{texts:?}");
    assert_eq!(texts[1], "user: third prompt", "{texts:?}");
}

/// A live turn that writes `edits`, each a file and what it holds after,
/// and saves its file checkpoint as the runtime does at the turn's end.
/// Returns the id of its prompt.
fn editing_turn(
    session: &mut InteractiveSession,
    config: &orca_core::config::RunConfig,
    prompt: &str,
    edits: &[(&str, &str)],
) -> String {
    live_turn(session, vec![Message::user(prompt.to_string())]);
    let writer = session.writer_mut().expect("a saved session");
    let id = writer.last_committed_message_id().expect("the prompt");
    let cwd = config
        .cwd
        .as_deref()
        .expect("a cwd")
        .canonicalize()
        .expect("canonical cwd");
    let conversation = session.conversation().clone();
    let turn = crate::rewind::begin_turn(config, &cwd, &id, &conversation, session.writer_mut())
        .expect("a checkpoint");
    for (name, text) in edits {
        turn.capture_pre_image(&cwd, &write_request(name));
        std::fs::write(cwd.join(name), text).expect("written");
    }
    let done = reply(&format!("done: {prompt}"));
    let writer = session.writer_mut().expect("a saved session");
    writer.append_message(&done).expect("saved");
    session.conversation_mut().messages.push(done);
    turn.finish(session)
        .expect("saved")
        .expect("the turn changed files");
    id
}

/// What `name` holds in the fixture's workspace.
fn workspace_text(fixture: &Fixture, name: &str) -> String {
    std::fs::read_to_string(fixture.cwd().join(name)).expect("a workspace file")
}

/// Restoring files goes back to how they were when the message was sent:
/// from its own checkpoint and the ones saved after it. Before, the
/// checkpoints were picked by the message's place among the person's
/// messages, which starts again after Esc, so a restore to a new second
/// prompt went back to before the second prompt Esc took back.
#[test]
fn restoring_files_after_esc_goes_back_to_the_message_only() {
    let fixture = Fixture::new();
    fixture.write_workspace_file("kept.txt", "kept 0\n");
    fixture.write_workspace_file("file.txt", "version 1\n");
    let (mut session, config) = resumed_session(&fixture);
    editing_turn(
        &mut session,
        &config,
        "first prompt",
        &[("kept.txt", "kept 1\n")],
    );
    editing_turn(
        &mut session,
        &config,
        "second prompt",
        &[("file.txt", "version 2\n")],
    );
    // Esc takes the second prompt back and leaves the files as they are.
    session.backtrack_last_user(&config).expect("taken back");
    let again = editing_turn(
        &mut session,
        &config,
        "second prompt again",
        &[("file.txt", "version 3\n")],
    );

    session
        .rewind_to_checkpoint(&config, &again, RewindMode::Code, false)
        .expect("files restored");

    assert_eq!(workspace_text(&fixture, "file.txt"), "version 2\n");
    assert_eq!(workspace_text(&fixture, "kept.txt"), "kept 1\n");
}

/// The same after `/compact`, after which the place of a message among the
/// person's messages starts again from the ones it kept.
#[test]
fn restoring_files_after_compact_goes_back_to_the_message_only() {
    let (fixture, mut session, config) = compactable_session();
    fixture.write_workspace_file("kept.txt", "kept 0\n");
    fixture.write_workspace_file("file.txt", "version 0\n");
    editing_turn(
        &mut session,
        &config,
        "prompt 9",
        &[("file.txt", "version 1\n")],
    );
    editing_turn(
        &mut session,
        &config,
        "prompt 10",
        &[("file.txt", "version 2\n"), ("kept.txt", "kept 1\n")],
    );
    editing_turn(
        &mut session,
        &config,
        "prompt 11",
        &[("file.txt", "version 3\n")],
    );
    compact(&mut session, &config);
    let target = editing_turn(
        &mut session,
        &config,
        "prompt 12",
        &[("file.txt", "version 4\n")],
    );
    let ordinals = read_snapshots(&fixture.transcript)
        .expect("the checkpoints")
        .iter()
        .map(|snapshot| snapshot.ordinal)
        .collect::<Vec<_>>();
    assert!(ordinals[3] < ordinals[0], "{ordinals:?}");

    session
        .rewind_to_checkpoint(&config, &target, RewindMode::Code, false)
        .expect("files restored");

    assert_eq!(workspace_text(&fixture, "file.txt"), "version 3\n");
    assert_eq!(workspace_text(&fixture, "kept.txt"), "kept 1\n");
}

/// Restoring files to a checkpoint that retention evicted is refused, for
/// the code and for both, in a dry run too, and nothing in the workspace
/// changes: its pre-images may be gone, so a restore would undo later work
/// and skip the rest. The conversation can still be rewound there.
#[test]
fn restoring_files_to_an_evicted_checkpoint_is_refused() {
    let fixture = Fixture::new();
    fixture.write_workspace_file("file.txt", "version 1\n");
    let (mut session, config) = resumed_session(&fixture);
    let first = editing_turn(
        &mut session,
        &config,
        "first prompt",
        &[("file.txt", "version 2\n")],
    );
    editing_turn(
        &mut session,
        &config,
        "second prompt",
        &[("file.txt", "version 3\n"), ("later.txt", "made later\n")],
    );
    crate::rewind::enforce_snapshot_retention_with_limit(
        session.writer_mut().expect("a saved session"),
        &fixture.session_id,
        1,
    )
    .expect("retention");
    let views = crate::rewind::checkpoint_views(&fixture.transcript).expect("the checkpoints");
    assert!(views[0].snapshot_evicted);
    let saved = std::fs::read_to_string(&fixture.transcript).expect("the file");

    for mode in [RewindMode::Code, RewindMode::Both] {
        for dry_run in [true, false] {
            let error = session
                .rewind_to_checkpoint(&config, &first, mode, dry_run)
                .expect_err("refused");
            let case = format!("{mode:?}, dry run {dry_run}: {error}");
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{case}");
            assert!(error.to_string().contains("snapshot_evicted"), "{case}");
        }
    }
    assert_eq!(workspace_text(&fixture, "file.txt"), "version 3\n");
    assert_eq!(workspace_text(&fixture, "later.txt"), "made later\n");
    assert_eq!(
        std::fs::read_to_string(&fixture.transcript).expect("the file"),
        saved,
        "no rewind is saved"
    );

    session
        .rewind_to_checkpoint(&config, &first, RewindMode::Conversation, false)
        .expect("the conversation is rewound");
    assert_eq!(workspace_text(&fixture, "file.txt"), "version 3\n");
}

/// Retention keeps the checkpoints saved last, and their pre-images, also
/// when the place of their message starts again. Before, it kept the ones
/// with the highest place, and dropped the checkpoint saved last.
#[test]
fn retention_keeps_the_checkpoints_saved_last() {
    let mut fixture = Fixture::new();
    for index in 0..3 {
        fixture.writer.enter_turn(TurnId::new());
        fixture
            .writer
            .append_message(&Message::user(format!("prompt {index}")))
            .expect("user message");
    }
    let store = fixture.store();
    let mut blobs = Vec::new();
    // The last is saved after `/compact`: its place starts again.
    for ((message_id, _), ordinal) in fixture.users().into_iter().zip([5, 6, 0]) {
        let blob = store
            .put_bytes(format!("before {ordinal}\n").as_bytes(), None)
            .expect("pre-image blob");
        let entry = SnapshotFileEntry {
            pre: Some(blob_ref(&PreImage::Blob(blob.clone()))),
            post_sha256: None,
        };
        let record = fixture.snapshot_record(
            message_id,
            ordinal,
            vec![(format!("file{ordinal}.txt"), entry)],
            None,
        );
        fixture
            .writer
            .append_file_snapshot(record)
            .expect("snapshot record");
        blobs.push(blob);
    }

    crate::rewind::enforce_snapshot_retention_with_limit(
        &mut fixture.writer,
        &fixture.session_id,
        2,
    )
    .expect("retention");

    let views = crate::rewind::checkpoint_views(&fixture.transcript).expect("views");
    let evicted = views
        .iter()
        .map(|view| view.snapshot_evicted)
        .collect::<Vec<_>>();
    assert_eq!(evicted, [true, false, false]);
    assert!(store.read_blob(&blobs[0]).is_err(), "collected");
    assert_eq!(store.read_blob(&blobs[2]).expect("kept"), b"before 0\n");
}

/// A retention record of an earlier version names an ordinal only: it
/// still evicts the checkpoints saved before it with that ordinal or a
/// lower one, and not one saved after it whose ordinal started again.
#[test]
fn a_retention_record_of_an_earlier_version_evicts_what_it_did() {
    let mut fixture = Fixture::new();
    for index in 0..3 {
        fixture.writer.enter_turn(TurnId::new());
        fixture
            .writer
            .append_message(&Message::user(format!("prompt {index}")))
            .expect("user message");
    }
    let users = fixture.users();
    let save = |fixture: &mut Fixture, user: usize, ordinal: u32| {
        let record = fixture.snapshot_record(users[user].0.clone(), ordinal, Vec::new(), None);
        fixture
            .writer
            .append_file_snapshot(record)
            .expect("snapshot record");
    };
    save(&mut fixture, 0, 0);
    save(&mut fixture, 1, 1);
    fixture
        .writer
        .append_snapshot_retention(crate::thread_store::SnapshotRetentionRecord {
            schema_version: 1,
            session_id: fixture.session_id.clone(),
            evicted_through_ordinal: 0,
            evicted_snapshots: None,
            recorded_at: chrono::Utc::now(),
        })
        .expect("retention record");
    save(&mut fixture, 2, 0);

    let views = crate::rewind::checkpoint_views(&fixture.transcript).expect("views");
    let evicted = views
        .iter()
        .map(|view| view.snapshot_evicted)
        .collect::<Vec<_>>();
    assert_eq!(evicted, [true, false, false]);
}

/// An earlier version could evict a checkpoint and keep one saved before it:
/// after `/compact` the ordinals started again, and it kept the highest.
/// Restoring files to the kept one needs what every later one saved, so it
/// is refused as evicted too, before any file changes.
#[test]
fn a_checkpoint_with_an_evicted_one_after_it_cannot_be_restored() {
    let mut fixture = Fixture::new();
    for index in 0..3 {
        fixture.writer.enter_turn(TurnId::new());
        fixture
            .writer
            .append_message(&Message::user(format!("prompt {index}")))
            .expect("user message");
    }
    let users = fixture.users();
    for (user, ordinal) in [(0, 1), (1, 2), (2, 0)] {
        let record = fixture.snapshot_record(users[user].0.clone(), ordinal, Vec::new(), None);
        fixture
            .writer
            .append_file_snapshot(record)
            .expect("snapshot record");
    }
    fixture
        .writer
        .append_snapshot_retention(crate::thread_store::SnapshotRetentionRecord {
            schema_version: 1,
            session_id: fixture.session_id.clone(),
            evicted_through_ordinal: 1,
            evicted_snapshots: None,
            recorded_at: chrono::Utc::now(),
        })
        .expect("retention record");

    let views = crate::rewind::checkpoint_views(&fixture.transcript).expect("views");
    let shown = views
        .iter()
        .map(|view| (view.snapshot_evicted, view.files_available))
        .collect::<Vec<_>>();
    assert_eq!(shown, [(true, false); 3]);
    let (mut session, config) = resumed_session(&fixture);
    let error = session
        .rewind_to_checkpoint(&config, &users[1].0, RewindMode::Code, false)
        .expect_err("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
    assert!(error.to_string().contains("snapshot_evicted"), "{error}");
}

/// "Summarize up to" a message after `/compact` summarizes what the
/// compaction had summarized too: the summary the conversation holds goes
/// in front of what was said before the message, as the model reads it.
/// Before, only the messages went, and the compaction's summary was then
/// dropped with the summary state.
#[test]
fn a_summary_up_to_a_message_after_compact_keeps_what_the_compaction_summarized() {
    let (fixture, mut session, config) = compactable_session();
    compact(&mut session, &config);
    let held = session.conversation().summary.clone();
    let parts = held
        .baseline
        .iter()
        .chain(&held.deltas)
        .cloned()
        .collect::<Vec<_>>();
    assert!(!parts.is_empty(), "the compaction summarized");
    for turn in [9, 10] {
        live_turn(
            &mut session,
            vec![
                Message::user(format!("prompt {turn}")),
                reply(&format!("reply {turn}")),
            ],
        );
    }
    let target = read_effective_user_messages(&fixture.transcript)
        .expect("the list")
        .into_iter()
        .find(|user| user.prompt == "prompt 10")
        .expect("prompt 10")
        .message_id;
    let split = crate::thread_store::read_transcript_split_at_message(&fixture.transcript, &target)
        .expect("a split");

    let said = crate::rewind::said_up_to(&split.before)
        .iter()
        .map(|message| match message {
            Message::System { content, .. } | Message::User { content, .. } => content.clone(),
            Message::Assistant { content, .. } => content.clone().unwrap_or_default(),
            _ => String::new(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    for part in &parts {
        assert!(said.contains(part.trim()), "{part:?} is not in {said:?}");
    }
    let summary_at = said.find(parts[0].trim()).expect("the summary");
    assert!(summary_at < said.find("prompt 9").expect("prompt 9"));
}

/// A fork starts a turn only at a person's prompt or at the prompt of a
/// turn Risso started, as a wake: not at what Risso adds inside a turn, as
/// the description of an image or a skill invoked with an argument. Before,
/// each of those started a turn of its own in the fork.
#[test]
fn a_fork_starts_turns_only_at_prompts() {
    use orca_core::conversation::{SKILL_INVOCATION_PREFIX, UserOrigin};

    let digest = "a".repeat(64);
    let mut fixture = Fixture::new();
    fixture.writer.enter_turn(TurnId::new());
    for message in [
        Message::user("prompt 1 with an image".to_string()),
        Message::user(format!(
            "[Image analysis:{digest}]\na chart\n[/Image analysis:{digest}]"
        ))
        .with_user_origin(UserOrigin::Risso),
        reply("reply 1"),
    ] {
        fixture.writer.append_message(&message).expect("message");
    }
    fixture.writer.enter_turn(TurnId::new());
    for message in [
        Message::user("prompt 2 $skill an argument".to_string()),
        Message::pinned_user(format!(
            "{SKILL_INVOCATION_PREFIX}{digest} null]\nthe skill, with an argument"
        ))
        .with_user_origin(UserOrigin::Risso),
        reply("reply 2"),
    ] {
        fixture.writer.append_message(&message).expect("message");
    }
    fixture.append_turn_from(
        UserOrigin::Risso,
        crate::runtime_host::ALARM_WAKE_PROMPT,
        "the alarm fired",
    );
    fixture.append_turn("prompt 4", "reply 4");

    let (fork, _config) = forked_session(&fixture);
    let fork_id = fork.session_id().expect("a saved fork").to_string();
    let parent_turns = shown_turns(&fixture.session_id);
    assert_eq!(parent_turns.len(), 4);
    assert_eq!(shown_turns(&fork_id), parent_turns);
}
