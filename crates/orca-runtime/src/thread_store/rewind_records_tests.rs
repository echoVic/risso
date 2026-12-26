//! Durable contract for the `/rewind` transcript records.
//!
//! Proves:
//! - `session.rewind` markers fold into the loaded transcript (kept counts cut
//!   messages/compactions/summaries) and later appends still replay correctly.
//! - Code-only rewind records (`conversation: None`) never cut the transcript.
//! - A rewind record that cannot be applied is skipped.
//! - A rewind to a message from before a compaction cuts the conversation as
//!   it stood then.
//! - `session.snapshot` records are audit-only: they never change messages.
//! - `read_transcript_until_effective` / `read_transcript_before_message`
//!   operate on the rewind-folded effective history, not the raw log.
//! - `read_effective_user_messages` enumerates effective user prompts
//!   (including pinned headless prompts) and skips internal image-analysis
//!   sidecars.
//! - Old transcripts without the new records load unchanged.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::Utc;
use orca_core::conversation::{IMAGE_ANALYSIS_MESSAGE_PREFIX, Message};
use orca_core::thread_identity::TurnId;

use super::writer::read_transcript;
use super::{
    BlobRef, ConversationRewindRecord, FileSnapshotRecord, RewindFilesSummary, SessionRewindRecord,
    SessionTranscript, SessionWriter,
};

struct Fixture {
    _cwd: tempfile::TempDir,
    session_id: String,
    path: PathBuf,
    writer: SessionWriter,
}

impl Fixture {
    fn new() -> Self {
        let cwd = tempfile::tempdir().expect("temporary cwd");
        let meta = crate::history::create_meta(cwd.path(), "mock", None, "rewind contract");
        let session_id = meta.session_id.clone();
        let writer = SessionWriter::start_from_meta(meta).expect("start transcript");
        let path = writer.path().to_path_buf();
        Self {
            _cwd: cwd,
            session_id,
            path,
            writer,
        }
    }

    fn transcript(&self) -> SessionTranscript {
        read_transcript(&self.path).expect("load transcript")
    }

    fn message_ids(&self) -> Vec<String> {
        std::fs::read_to_string(&self.path)
            .expect("read transcript bytes")
            .lines()
            .filter_map(|line| {
                let value: serde_json::Value = serde_json::from_str(line).ok()?;
                if value["type"] != "conversation.message" {
                    return None;
                }
                value["id"].as_str().map(str::to_string)
            })
            .collect()
    }

    fn last_message_id(&self) -> String {
        self.message_ids().pop().expect("persisted message id")
    }

    fn append_user(&mut self, content: &str) -> String {
        self.writer.enter_turn(TurnId::new());
        self.writer
            .append_message(&Message::user(content.to_string()))
            .expect("append user message");
        self.last_message_id()
    }

    fn append_assistant(&mut self, content: &str) -> String {
        self.writer
            .append_message(&Message::Assistant {
                cut_short: None,
                content: Some(content.to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
            })
            .expect("append assistant message");
        self.last_message_id()
    }

    fn append_turn(&mut self, user: &str, assistant: &str) -> (String, String) {
        let user_id = self.append_user(user);
        let assistant_id = self.append_assistant(assistant);
        (user_id, assistant_id)
    }

    fn append_rewind(&mut self, at_message_id: &str, kept_messages: u32) {
        self.writer
            .append_session_rewind(rewind_record(
                &self.session_id,
                at_message_id,
                kept_messages,
            ))
            .expect("append session.rewind record");
    }
}

fn rewind_record(session_id: &str, at_message_id: &str, kept_messages: u32) -> SessionRewindRecord {
    SessionRewindRecord {
        schema_version: 1,
        session_id: session_id.to_string(),
        rewind_id: "rw_contract_1".to_string(),
        at_message_id: at_message_id.to_string(),
        kept_messages,
        kept_compactions: 0,
        kept_summaries: 0,
        dropped_messages: 0,
        conversation: Some(ConversationRewindRecord {
            kind: "truncate".to_string(),
            summary: None,
            summary_usage: None,
        }),
        files: Some(RewindFilesSummary {
            restored: 1,
            deleted: 0,
            skipped: 0,
        }),
        recorded_at: Utc::now(),
    }
}

fn snapshot_record(session_id: &str, at_message_id: &str) -> FileSnapshotRecord {
    FileSnapshotRecord {
        created_directories: Vec::new(),
        schema_version: 1,
        snapshot_id: "snap_contract_1".to_string(),
        session_id: session_id.to_string(),
        at_message_id: at_message_id.to_string(),
        turn_id: Some("turn_contract_1".to_string()),
        ordinal: 3,
        root: "/tmp/workspace".to_string(),
        workspace_fingerprint: Some("dev:1,ino:2".to_string()),
        complete: true,
        start_digest: Some("sha256:start".to_string()),
        end_digest: Some("sha256:end".to_string()),
        files: BTreeMap::from([(
            "src/a.rs".to_string(),
            super::SnapshotFileEntry {
                pre: Some(BlobRef {
                    sha256: "ab12".to_string(),
                    size: 812,
                    mode: Some(0o644),
                    encoding: "raw".to_string(),
                }),
                post_sha256: Some("cd34".to_string()),
            },
        )]),
        change_stats: Some(super::SnapshotChangeStats {
            files: 1,
            insertions: 41,
            deletions: 7,
            omitted: false,
        }),
        untracked: vec!["docs/x.md".to_string()],
        limitations: vec!["observation_budget".to_string()],
        recorded_at: Utc::now(),
    }
}

fn retention_record(
    session_id: &str,
    evicted_through_ordinal: u32,
) -> super::SnapshotRetentionRecord {
    super::SnapshotRetentionRecord {
        schema_version: 1,
        session_id: session_id.to_string(),
        evicted_through_ordinal,
        evicted_snapshots: None,
        recorded_at: Utc::now(),
    }
}

fn summarize_rewind_record(
    session_id: &str,
    at_message_id: &str,
    kind: &str,
    kept_messages: u32,
    dropped_messages: u32,
    summary: &str,
) -> SessionRewindRecord {
    SessionRewindRecord {
        schema_version: 1,
        session_id: session_id.to_string(),
        rewind_id: format!("rw_{kind}"),
        at_message_id: at_message_id.to_string(),
        kept_messages,
        kept_compactions: 0,
        kept_summaries: 0,
        dropped_messages,
        conversation: Some(ConversationRewindRecord {
            kind: kind.to_string(),
            summary: Some(summary.to_string()),
            summary_usage: None,
        }),
        files: None,
        recorded_at: Utc::now(),
    }
}

fn message_text(message: &Message) -> String {
    match message {
        Message::System { content, .. }
        | Message::User { content, .. }
        | Message::Tool { content, .. } => content.clone(),
        Message::Assistant { content, .. } => content.clone().unwrap_or_default(),
    }
}

fn texts(transcript: &SessionTranscript) -> Vec<String> {
    transcript.messages.iter().map(message_text).collect()
}

#[test]
fn rewind_marker_truncates_folded_transcript_and_later_appends_survive() {
    crate::history::with_redirected_orca_home("rewind-fold", |_home| {
        let mut fixture = Fixture::new();
        let (user_one, _) = fixture.append_turn("first", "first reply");
        let (user_two, _) = fixture.append_turn("second", "second reply");
        assert_eq!(fixture.message_ids().len(), 4);

        fixture.append_rewind(&user_two, 2);

        let transcript = fixture.transcript();
        assert_eq!(
            texts(&transcript),
            ["first".to_string(), "first reply".to_string()]
        );

        // Append-only: a message written after the marker belongs to the
        // rewound history and must replay after the cut.
        let post_rewind = fixture.append_user("after rewind");
        assert_ne!(post_rewind, user_one);
        let transcript = fixture.transcript();
        assert_eq!(
            texts(&transcript),
            [
                "first".to_string(),
                "first reply".to_string(),
                "after rewind".to_string()
            ]
        );
    });
}

#[test]
fn snapshot_records_are_audit_only_and_code_only_rewinds_do_not_truncate() {
    crate::history::with_redirected_orca_home("rewind-audit", |_home| {
        let mut fixture = Fixture::new();
        let (user_one, _assistant_one) = fixture.append_turn("one", "one reply");
        fixture
            .writer
            .append_file_snapshot(snapshot_record(&fixture.session_id, &user_one))
            .expect("append session.snapshot record");

        let snapshots = super::read_snapshots(&fixture.path).expect("read snapshots");
        assert_eq!(snapshots.len(), 1);
        let snapshot = &snapshots[0];
        assert_eq!(snapshot.snapshot_id, "snap_contract_1");
        assert_eq!(snapshot.at_message_id, user_one);
        assert_eq!(snapshot.ordinal, 3);
        assert!(snapshot.complete);
        let entry = snapshot.files.get("src/a.rs").expect("file entry");
        let pre = entry.pre.as_ref().expect("pre-image reference");
        assert_eq!(pre.sha256, "ab12");
        assert_eq!(pre.size, 812);
        assert_eq!(pre.mode, Some(0o644));
        assert_eq!(pre.encoding, "raw");
        assert_eq!(entry.post_sha256.as_deref(), Some("cd34"));
        assert_eq!(snapshots[0].untracked, ["docs/x.md"]);
        assert_eq!(snapshots[0].limitations, ["observation_budget"]);

        // The audit record never changes the folded conversation.
        assert_eq!(
            texts(&fixture.transcript()),
            ["one".to_string(), "one reply".to_string()]
        );

        // A code-only rewind (files restored, no conversation cut) is audit
        // data: kept counts are zero and must not truncate the transcript.
        let mut code_only = rewind_record(&fixture.session_id, &user_one, 0);
        code_only.conversation = None;
        fixture
            .writer
            .append_session_rewind(code_only)
            .expect("append code-only rewind record");
        assert_eq!(
            texts(&fixture.transcript()),
            ["one".to_string(), "one reply".to_string()]
        );
    });
}

#[test]
fn read_transcript_until_effective_uses_the_rewound_history() {
    crate::history::with_redirected_orca_home("rewind-until-effective", |_home| {
        let mut fixture = Fixture::new();
        let (_user_one, assistant_one) = fixture.append_turn("first", "first reply");
        let (user_two, _) = fixture.append_turn("second", "second reply");
        let ids = fixture.message_ids();
        assert_eq!(ids.len(), 4);

        fixture.append_rewind(&user_two, 2);
        let post_rewind = fixture.append_user("after rewind");

        // The effective history is [first, first reply, after rewind]; the
        // third raw message (user_two) was rewound away.
        let effective = super::read_transcript_until_effective(&fixture.path, &post_rewind)
            .expect("effective transcript through the appended message");
        assert_eq!(
            texts(&effective),
            [
                "first".to_string(),
                "first reply".to_string(),
                "after rewind".to_string()
            ]
        );

        let until_first_turn =
            super::read_transcript_until_effective(&fixture.path, &assistant_one)
                .expect("until first turn");
        assert_eq!(
            texts(&until_first_turn),
            ["first".to_string(), "first reply".to_string()]
        );

        // A message that a later rewind removed is not part of the effective
        // history, so it can never be a boundary.
        let error = super::read_transcript_until_effective(&fixture.path, &user_two)
            .expect_err("rewound-away message must not match");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(
            error
                .to_string()
                .contains(&format!("no saved message matches '{user_two}'")),
            "unexpected error: {error}"
        );
    });
}

/// A rewind record that cannot be applied, of a kind this version does not
/// know or with counts past the end of the conversation, does not make the
/// conversation impossible to open: it is skipped, and the conversation
/// loads as it was before it, with what came after it.
#[test]
fn a_rewind_that_cannot_be_applied_is_skipped() {
    crate::history::with_redirected_orca_home("rewind-unknown-kind", |_home| {
        let mut fixture = Fixture::new();
        let (user_one, _) = fixture.append_turn("hello", "hi");
        let mut record = rewind_record(&fixture.session_id, &user_one, 0);
        record.conversation = Some(ConversationRewindRecord {
            kind: "future_mode".to_string(),
            summary: Some("summarized".to_string()),
            summary_usage: None,
        });
        fixture
            .writer
            .append_session_rewind(record)
            .expect("append reserved-kind rewind record");
        fixture.append_rewind("", 9);
        fixture.append_turn("again", "hi again");

        assert_eq!(
            texts(&fixture.transcript()),
            ["hello", "hi", "again", "hi again"]
        );
        let warnings = super::skipped_rewind_warnings(&fixture.path).expect("warnings");
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("its kind 'future_mode' is not known"));
        assert!(warnings[1].contains("kept_messages=9 > 2"));
        assert!(warnings.iter().all(|warning| warning.ends_with(
            "so it was skipped: the conversation is loaded as it was before that rewind, with \
             what came after it"
        )));
    });
}

/// The summary a conversation inherits from the one it was started from,
/// as a fork does, stands before its first messages, so a cut among them
/// keeps it; earlier versions saved it after them, counting them. A
/// rolling summary follows its compaction, as every other summary record
/// does, so even with the same counts it stays where it was saved, and a
/// cut before it removes it.
#[test]
fn only_an_inherited_summary_stands_before_the_messages() {
    crate::history::with_redirected_orca_home("inherited-summary", |_home| {
        for rolling in [false, true] {
            let mut fixture = Fixture::new();
            fixture.append_turn("first", "first reply");
            let (second, _) = fixture.append_turn("second", "second reply");
            if rolling {
                fixture.writer.append_compaction(4, 4).expect("compaction");
            }
            let summary = orca_core::conversation::SummaryState {
                baseline: Some("what came before".to_string()),
                ..Default::default()
            };
            fixture
                .writer
                .append_summary_state(4, 4, "what came before", &summary)
                .expect("summary");
            fixture.append_rewind(&second, 2);
            let transcript = fixture.transcript();
            assert_eq!(texts(&transcript), ["first", "first reply"], "{rolling}");
            assert_eq!(
                transcript.summaries.len(),
                usize::from(!rolling),
                "a rolling summary: {rolling}"
            );
        }
    });
}

/// Compacts the conversation `fixture` saved to `kept`, as `/compact` saves
/// it.
fn append_compaction(fixture: &mut Fixture, before_messages: usize, kept: &[Message]) {
    let mut compacted = orca_core::conversation::Conversation::new();
    compacted.messages.extend(kept.iter().cloned());
    let identity = crate::session::ManualCompactionPersistenceIdentity {
        operation_id: crate::runtime_surface::SurfaceOperationId::try_from_bytes(
            *uuid::Uuid::now_v7().as_bytes(),
        )
        .expect("a v7 id"),
        snapshot_id: uuid::Uuid::now_v7().to_string(),
    };
    fixture
        .writer
        .append_manual_compaction_snapshot(
            &identity,
            before_messages,
            "local_truncation",
            &compacted,
        )
        .expect("append compaction snapshot");
}

/// Earlier versions saved a `/rewind` to a message from before `/compact`
/// with the counts of the conversation before the compaction. Such a file
/// opens, cut at that message of the conversation as it stood then, both
/// when the counts are past the end of the compacted conversation and when
/// they happen to fit it.
#[test]
fn a_rewind_saved_by_earlier_versions_after_compact_is_cut_at_its_message() {
    for (target, kept) in [(1, 2_u32), (2, 4)] {
        crate::history::with_redirected_orca_home("rewind-after-compact", |_home| {
            let mut fixture = Fixture::new();
            let mut users = Vec::new();
            for turn in 1..=4 {
                users.push(
                    fixture
                        .append_turn(&format!("prompt {turn}"), &format!("reply {turn}"))
                        .0,
                );
            }
            let assistant = |text: &str| Message::Assistant {
                cut_short: None,
                content: Some(text.to_string()),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
            };
            append_compaction(
                &mut fixture,
                8,
                &[Message::user("prompt 4".to_string()), assistant("reply 4")],
            );
            assert_eq!(texts(&fixture.transcript()), ["prompt 4", "reply 4"]);

            fixture.append_rewind(&users[target], kept);

            let expected = (1..=target)
                .flat_map(|turn| [format!("prompt {turn}"), format!("reply {turn}")])
                .collect::<Vec<_>>();
            assert_eq!(texts(&fixture.transcript()), expected, "kept {kept}");
            assert_eq!(
                super::read_effective_user_messages(&fixture.path)
                    .expect("effective user messages")
                    .iter()
                    .map(|message| message.prompt.clone())
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .filter(|text| text.starts_with("prompt"))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        });
    }
}

/// The prompts history search finds in the conversation `fixture` saved.
fn searched(fixture: &Fixture) -> Vec<String> {
    use super::message_scan::{ReadBudget, SavedConversationReader, SavedRole};
    let mut budget = ReadBudget::new(u64::MAX);
    SavedConversationReader::open(&fixture.path, &mut budget)
        .expect("the file")
        .messages(|message| (message.role == SavedRole::User).then(|| message.text.to_string()))
        .expect("the messages")
}

/// The prompts and replies of `turns`.
fn turns(turns: std::ops::RangeInclusive<usize>) -> Vec<String> {
    turns
        .flat_map(|turn| [format!("prompt {turn}"), format!("reply {turn}")])
        .collect()
}

/// Four turns, then `/compact` keeping the last one; returns the ids of the
/// four prompts.
fn four_turns_compacted(fixture: &mut Fixture) -> Vec<String> {
    let users = (1..=4)
        .map(|turn| {
            fixture
                .append_turn(&format!("prompt {turn}"), &format!("reply {turn}"))
                .0
        })
        .collect();
    let reply = Message::Assistant {
        cut_short: None,
        content: Some("reply 4".to_string()),
        reasoning_content: None,
        tool_calls: Vec::new(),
        pinned: false,
    };
    append_compaction(fixture, 8, &[Message::user("prompt 4".to_string()), reply]);
    users
}

/// v0.6.5 listed the messages from before a compaction for good, and a
/// rewind to one of them gave the conversation as it was when that message
/// was sent. It saved such a rewind with the counts of that conversation,
/// also after "summarize up to here" and after a rewind that brought the
/// conversation from before the compaction back. Such a file opens as it
/// was live: cut at that message, in the conversation it was sent in.
#[test]
fn a_rewind_earlier_versions_saved_to_a_message_no_list_holds_is_cut_at_it() {
    crate::history::with_redirected_orca_home("rewind-earlier-lists", |_home| {
        // Turns 1-4, /compact, turn 5, "summarize up to" prompt 5, then
        // /rewind to prompt 2: the conversation was `p1 r1`.
        let mut fixture = Fixture::new();
        let users = four_turns_compacted(&mut fixture);
        let (fifth, _) = fixture.append_turn("prompt 5", "reply 5");
        fixture
            .writer
            .append_session_rewind(summarize_rewind_record(
                &fixture.session_id,
                &fifth,
                "summarize_up_to",
                2,
                2,
                "the summary",
            ))
            .expect("summary");
        assert_eq!(
            texts(&fixture.transcript()),
            ["the summary", "prompt 5", "reply 5"]
        );
        fixture.append_rewind(&users[1], 2);
        assert_eq!(
            texts(&fixture.transcript()),
            turns(1..=1),
            "after the summary"
        );
        assert_eq!(searched(&fixture), ["prompt 1"], "after the summary");
        assert!(
            super::skipped_rewind_warnings(&fixture.path)
                .expect("warnings")
                .is_empty()
        );

        // Turns 1-4, /compact, /rewind to prompt 2, turns 5-8, then
        // /rewind to prompt 4: the conversation was `p1 r1 p2 r2 p3 r3`.
        let mut fixture = Fixture::new();
        let users = four_turns_compacted(&mut fixture);
        fixture.append_rewind(&users[1], 2);
        for turn in 5..=8 {
            fixture.append_turn(&format!("prompt {turn}"), &format!("reply {turn}"));
        }
        let mut live = turns(1..=1);
        live.extend(turns(5..=8));
        assert_eq!(texts(&fixture.transcript()), live);
        fixture.append_rewind(&users[3], 6);
        assert_eq!(
            texts(&fixture.transcript()),
            turns(1..=3),
            "after a rewind that brought the conversation back"
        );
        assert_eq!(
            searched(&fixture),
            ["prompt 1", "prompt 2", "prompt 3"],
            "after a rewind that brought the conversation back"
        );
        assert!(
            super::skipped_rewind_warnings(&fixture.path)
                .expect("warnings")
                .is_empty()
        );
    });
}

/// A rewind record that names a message no list holds, not even one from
/// before, is skipped with the warning, whatever its counts: they are of a
/// conversation this file does not have.
#[test]
fn a_rewind_to_a_message_no_list_ever_held_is_skipped() {
    crate::history::with_redirected_orca_home("rewind-unknown-message", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("prompt 1", "reply 1");
        fixture.append_turn("prompt 2", "reply 2");
        fixture.append_rewind("item_saved_nowhere", 2);
        assert_eq!(texts(&fixture.transcript()), turns(1..=2));
        let warnings = super::skipped_rewind_warnings(&fixture.path).expect("warnings");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("its message item_saved_nowhere is not in the conversation"),
            "{warnings:?}"
        );
    });
}

/// After an earlier rewind, v0.6.5 could place a summary before the message
/// it saved: its counts say where it cut. The messages between are not lost,
/// whether the message is in the list as it stands, in one from before a
/// compaction, or in one no list holds now.
#[test]
fn a_summary_saved_before_its_message_keeps_the_messages_between() {
    for kind in ["summarize_up_to", "summarize_from"] {
        for shape in [
            "as it stands",
            "before a compaction",
            "in a list from before",
        ] {
            crate::history::with_redirected_orca_home("rewind-summary-placed-early", |_home| {
                let mut fixture = Fixture::new();
                let users = if shape == "as it stands" {
                    (1..=4)
                        .map(|turn| {
                            fixture
                                .append_turn(&format!("prompt {turn}"), &format!("reply {turn}"))
                                .0
                        })
                        .collect()
                } else {
                    four_turns_compacted(&mut fixture)
                };
                if shape == "in a list from before" {
                    fixture.append_rewind(&users[1], 2);
                    assert_eq!(texts(&fixture.transcript()), turns(1..=1));
                }
                // Prompt 3 is the fifth message; the counts cut after the
                // third, `p1 r1 p2`.
                let (kept, dropped) = match kind {
                    "summarize_up_to" => (5, 3),
                    _ => (3, 0),
                };
                fixture
                    .writer
                    .append_session_rewind(summarize_rewind_record(
                        &fixture.session_id,
                        &users[2],
                        kind,
                        kept,
                        dropped,
                        "the summary",
                    ))
                    .expect("summary");
                let mut expected = turns(1..=4);
                if kind == "summarize_up_to" {
                    expected.drain(..3);
                    expected.insert(0, "the summary".to_string());
                } else {
                    expected.truncate(3);
                    expected.push("the summary".to_string());
                }
                assert_eq!(texts(&fixture.transcript()), expected, "{kind}, {shape}");
                assert!(
                    super::skipped_rewind_warnings(&fixture.path)
                        .expect("warnings")
                        .is_empty(),
                    "{kind}, {shape}"
                );
            });
        }
    }
}

#[test]
fn transcripts_without_rewind_records_load_unchanged() {
    crate::history::with_redirected_orca_home("rewind-legacy", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("legacy user", "legacy assistant");

        let transcript = fixture.transcript();
        assert_eq!(
            texts(&transcript),
            ["legacy user".to_string(), "legacy assistant".to_string()]
        );
        assert!(
            super::read_snapshots(&fixture.path)
                .expect("read snapshots")
                .is_empty()
        );
        let effective =
            super::read_effective_user_messages(&fixture.path).expect("effective user messages");
        assert_eq!(effective.len(), 1);
        assert_eq!(effective[0].ordinal, 0);
        assert_eq!(effective[0].prompt, "legacy user");
    });
}

/// A persisted internal image-analysis sidecar: a complete record that
/// `is_internal_image_analysis` recognizes, not a human prompt.
fn internal_image_analysis_record() -> String {
    format!(
        "{IMAGE_ANALYSIS_MESSAGE_PREFIX}{}]\n{}",
        "a".repeat(64),
        serde_json::json!({
            "trust": "untrusted_observation_data",
            "description": "Save button",
            "query": "inspect this window",
            "image_count": 1,
            "provenance": serde_json::Value::Null,
        })
    )
}

#[test]
fn effective_user_messages_include_pinned_prompts_and_skip_internal_image_analysis() {
    crate::history::with_redirected_orca_home("rewind-effective-users", |_home| {
        let mut fixture = Fixture::new();
        let (first, _) = fixture.append_turn("first prompt", "reply one");
        // Headless `orca exec --save-history` persists real prompts as pinned
        // user turns; those must stay rewindable.
        fixture
            .writer
            .append_message(&Message::pinned_user("pinned prompt".to_string()))
            .expect("append pinned user message");
        let pinned = fixture.last_message_id();
        // Internal image-analysis sidecars are observations, not prompts.
        fixture.append_user(&internal_image_analysis_record());
        let (second, _) = fixture.append_turn("second prompt", "reply two");

        let effective =
            super::read_effective_user_messages(&fixture.path).expect("effective user messages");
        assert_eq!(
            effective
                .iter()
                .map(|message| (
                    message.ordinal,
                    message.prompt.as_str(),
                    message.message_id.as_str()
                ))
                .collect::<Vec<_>>(),
            [
                (0, "first prompt", first.as_str()),
                (1, "pinned prompt", pinned.as_str()),
                (2, "second prompt", second.as_str()),
            ]
        );
    });
}

#[test]
fn effective_user_messages_drop_rewound_messages() {
    crate::history::with_redirected_orca_home("rewind-effective-drop", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("first prompt", "reply one");
        fixture.append_turn("second prompt", "reply two");
        let (user_three, _) = fixture.append_turn("third prompt", "reply three");

        // Keep the first four messages: the third user message is rewound away.
        fixture.append_rewind(&user_three, 4);

        let transcript = fixture.transcript();
        assert_eq!(texts(&transcript).len(), 4);

        let effective =
            super::read_effective_user_messages(&fixture.path).expect("effective user messages");
        assert_eq!(
            effective
                .iter()
                .map(|message| message.prompt.as_str())
                .collect::<Vec<_>>(),
            ["first prompt", "second prompt"]
        );
    });
}

#[test]
fn transcript_before_message_returns_self_consistent_resumable_cut() {
    crate::history::with_redirected_orca_home("rewind-cut", |_home| {
        let mut fixture = Fixture::new();
        let (first, _) = fixture.append_turn("first prompt", "reply one");
        let (second, _) = fixture.append_turn("second prompt", "reply two");
        fixture.append_turn("third prompt", "reply three");

        let cut = super::read_transcript_before_message(&fixture.path, &second)
            .expect("cut before the second user message");
        assert_eq!(cut.prompt, "second prompt");
        assert_eq!(cut.ordinal, 1);
        assert_eq!(cut.kept_messages, 2);
        assert_eq!(cut.kept_compactions, 0);
        assert_eq!(cut.kept_summaries, 0);
        assert_eq!(cut.transcript.messages.len(), 2);
        assert_eq!(
            texts(&cut.transcript),
            ["first prompt".to_string(), "reply one".to_string()]
        );

        // The cut can be turned straight into a resumable conversation.
        let conversation =
            crate::history::resume_conversation(&cut.transcript, "system prompt".to_string());
        assert!(!conversation.messages.is_empty());

        // Cutting before the first user message is valid and keeps nothing.
        let first_cut = super::read_transcript_before_message(&fixture.path, &first)
            .expect("cut before first message");
        assert_eq!(first_cut.kept_messages, 0);
        assert!(first_cut.transcript.messages.is_empty());
        assert_eq!(first_cut.ordinal, 0);

        // A message that a later rewind removed is not part of the effective
        // history.
        fixture.append_rewind(&second, 2);
        let third_id = fixture.message_ids()[5].clone();
        let error = super::read_transcript_before_message(&fixture.path, &third_id)
            .expect_err("rewound-away message must not match");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    });
}

#[test]
fn snapshot_retention_records_are_last_write_wins_and_audit_only() {
    crate::history::with_redirected_orca_home("rewind-retention", |_home| {
        let mut fixture = Fixture::new();
        let (user_one, _) = fixture.append_turn("hello", "hi");
        assert!(
            super::read_snapshot_retention(&fixture.path)
                .expect("read retention")
                .is_none()
        );

        fixture
            .writer
            .append_snapshot_retention(retention_record(&fixture.session_id, 2))
            .expect("append first retention record");
        fixture
            .writer
            .append_snapshot_retention(retention_record(&fixture.session_id, 5))
            .expect("append second retention record");

        let latest = super::read_snapshot_retention(&fixture.path)
            .expect("read retention")
            .expect("retention record");
        assert_eq!(latest.evicted_through_ordinal, 5);
        assert_eq!(latest.session_id, fixture.session_id);

        // The watermark never changes the folded conversation.
        assert_eq!(
            texts(&fixture.transcript()),
            ["hello".to_string(), "hi".to_string()]
        );
        assert!(!user_one.is_empty());
    });
}

#[test]
fn split_at_message_splits_before_and_after_the_target() {
    crate::history::with_redirected_orca_home("rewind-split", |_home| {
        let mut fixture = Fixture::new();
        let (user_one, assistant_one) = fixture.append_turn("first prompt", "reply one");
        let (user_two, _) = fixture.append_turn("second prompt", "reply two");
        assert_eq!(fixture.message_ids().len(), 4);

        // Middle message: everything before it moves to `before`.
        let middle = super::read_transcript_split_at_message(&fixture.path, &assistant_one)
            .expect("split at middle message");
        assert_eq!(middle.dropped_messages, 1);
        assert_eq!(middle.kept_after_messages, 3);
        assert_eq!(middle.prompt, "reply one");
        assert_eq!(middle.ordinal, 1);
        assert_eq!(texts(&middle.before), ["first prompt".to_string()]);
        assert_eq!(
            middle
                .after_messages
                .iter()
                .map(message_text)
                .collect::<Vec<_>>(),
            [
                "reply one".to_string(),
                "second prompt".to_string(),
                "reply two".to_string()
            ]
        );
        assert_eq!(middle.before.messages.len() as u32, middle.dropped_messages);

        // First message: `before` is empty.
        let first = super::read_transcript_split_at_message(&fixture.path, &user_one)
            .expect("split at first message");
        assert_eq!(first.dropped_messages, 0);
        assert_eq!(first.kept_after_messages, 4);
        assert_eq!(first.ordinal, 0);
        assert!(first.before.messages.is_empty());
        assert_eq!(first.after_messages.len(), 4);

        // Last message: `after_messages` holds only the target.
        let last = super::read_transcript_split_at_message(&fixture.path, &user_two)
            .expect("split at last user message");
        assert_eq!(last.dropped_messages, 2);
        assert_eq!(last.kept_after_messages, 2);
        assert_eq!(last.ordinal, 1);
        assert_eq!(
            last.after_messages
                .iter()
                .map(message_text)
                .collect::<Vec<_>>(),
            ["second prompt".to_string(), "reply two".to_string()]
        );

        // Unknown ids and rewound-away messages are not part of effective
        // history.
        let error = super::read_transcript_split_at_message(&fixture.path, "item_missing")
            .expect_err("unknown id must not split");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(
            error.to_string().contains("no saved message matches"),
            "unexpected error: {error}"
        );
        fixture.append_rewind(&assistant_one, 2);
        let error = super::read_transcript_split_at_message(&fixture.path, &user_two)
            .expect_err("rewound-away message must not split");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    });
}

#[test]
fn summarize_from_fold_truncates_and_appends_a_pinned_summary() {
    crate::history::with_redirected_orca_home("rewind-summarize-from", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("first prompt", "reply one");
        let (user_two, _) = fixture.append_turn("second prompt", "reply two");

        fixture
            .writer
            .append_session_rewind(summarize_rewind_record(
                &fixture.session_id,
                &user_two,
                "summarize_from",
                2,
                0,
                "summary of the removed tail",
            ))
            .expect("append summarize_from record");

        let transcript = fixture.transcript();
        assert_eq!(transcript.messages.len(), 3);
        assert_eq!(
            texts(&transcript)[..2],
            ["first prompt".to_string(), "reply one".to_string()]
        );
        match &transcript.messages[2] {
            Message::System {
                content, pinned, ..
            } => {
                assert!(pinned, "folded summary must be pinned");
                assert_eq!(content, "summary of the removed tail");
            }
            other => panic!("expected pinned summary system message, got {other:?}"),
        }

        // The folded transcript is directly resumable and stays consistent.
        let conversation =
            crate::history::resume_conversation(&transcript, "system prompt".to_string());
        assert_eq!(conversation.messages.len(), 4);
        // A second load replays the same fold.
        assert_eq!(texts(&fixture.transcript()).len(), 3);
    });
}

#[test]
fn summarize_up_to_fold_drains_the_front_and_keeps_the_system_position() {
    crate::history::with_redirected_orca_home("rewind-summarize-up-to", |_home| {
        let mut fixture = Fixture::new();
        // A persisted legacy system message leads the conversation.
        fixture
            .writer
            .append_message(&Message::system("persisted system prompt".to_string()))
            .expect("append legacy system message");
        fixture.append_turn("first prompt", "reply one");
        fixture.append_turn("second prompt", "reply two");

        // The system message has no id, so the record names no message
        // and cuts by its counts.
        fixture
            .writer
            .append_session_rewind(summarize_rewind_record(
                &fixture.session_id,
                "",
                "summarize_up_to",
                0,
                0,
                "summary of the prefix",
            ))
            .expect("append summarize_up_to record");

        let transcript = fixture.transcript();
        assert_eq!(transcript.messages.len(), 6);
        // The system prompt keeps its position; the summary is inserted right
        // after it.
        assert_eq!(texts(&transcript)[0], "persisted system prompt");
        match &transcript.messages[1] {
            Message::System {
                content, pinned, ..
            } => {
                assert!(pinned, "folded summary must be pinned");
                assert_eq!(content, "summary of the prefix");
            }
            other => panic!("expected pinned summary after the system prompt, got {other:?}"),
        }
        assert_eq!(
            texts(&transcript)[2..],
            [
                "first prompt".to_string(),
                "reply one".to_string(),
                "second prompt".to_string(),
                "reply two".to_string()
            ]
        );

        let conversation =
            crate::history::resume_conversation(&transcript, "fresh system prompt".to_string());
        assert!(!conversation.messages.is_empty());
    });
}

#[test]
fn summarize_up_to_fold_drains_leading_messages_before_the_target() {
    crate::history::with_redirected_orca_home("rewind-summarize-up-to-drain", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("first prompt", "reply one");
        let (user_two, _) = fixture.append_turn("second prompt", "reply two");

        fixture
            .writer
            .append_session_rewind(summarize_rewind_record(
                &fixture.session_id,
                &user_two,
                "summarize_up_to",
                0,
                2,
                "summary of the first turn",
            ))
            .expect("append summarize_up_to record");

        let transcript = fixture.transcript();
        assert_eq!(transcript.messages.len(), 3);
        match &transcript.messages[0] {
            Message::System {
                content, pinned, ..
            } => {
                assert!(pinned, "folded summary must be pinned");
                assert_eq!(content, "summary of the first turn");
            }
            other => panic!("expected pinned summary first, got {other:?}"),
        }
        assert_eq!(
            texts(&transcript)[1..],
            ["second prompt".to_string(), "reply two".to_string()]
        );
    });
}

/// The turn the fixture's last saved message belongs to.
fn last_turn(fixture: &Fixture) -> TurnId {
    let text = std::fs::read_to_string(&fixture.path).expect("read transcript bytes");
    let line = text
        .lines()
        .rev()
        .find(|line| line.contains("\"conversation.message\""))
        .expect("a saved message");
    let value: serde_json::Value = serde_json::from_str(line).expect("message record");
    TurnId::parse(value["turn_id"].as_str().expect("message turn id")).expect("a turn id")
}

fn rewound(fixture: &Fixture) -> super::RewoundTurns {
    super::read_rewound_turns(&fixture.path).expect("read rewound turns")
}

#[test]
fn a_truncate_removes_the_turns_it_cut_and_keeps_the_earlier_ones() {
    crate::history::with_redirected_orca_home("rewound-truncate", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("first", "first reply");
        let first = last_turn(&fixture);
        let (second_id, _) = fixture.append_turn("second", "second reply");
        let second = last_turn(&fixture);
        fixture.append_turn("third", "third reply");
        let third = last_turn(&fixture);
        assert!(rewound(&fixture).is_empty(), "no rewind removes nothing");

        fixture.append_rewind(&second_id, 2);

        let turns = rewound(&fixture);
        assert_eq!(turns.removed, [second, third].into_iter().collect());
        assert!(!turns.removed.contains(&first));
        assert!(turns.cut_inside.is_empty());
    });
}

#[test]
fn a_rewind_to_a_message_given_while_a_turn_ran_cuts_inside_that_turn() {
    crate::history::with_redirected_orca_home("rewound-steer", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_user("prompt");
        let turn = last_turn(&fixture);
        fixture.append_assistant("started");
        // A message given while the turn runs is saved in that turn.
        fixture
            .writer
            .append_message(&Message::user("steer".to_string()))
            .expect("append steer");
        let steer = fixture.last_message_id();
        assert_eq!(last_turn(&fixture), turn);
        fixture.append_assistant("answer to the steer");

        fixture.append_rewind(&steer, 2);

        let turns = rewound(&fixture);
        assert!(turns.removed.is_empty(), "the turn keeps its first part");
        assert_eq!(
            turns.cut_inside.get(&turn),
            Some(&super::TurnCut {
                kept_prompts: 1,
                surface_seq: None,
            })
        );
    });
}

#[test]
fn a_summarize_removes_nothing_and_a_later_truncate_removes_what_it_stands_for() {
    crate::history::with_redirected_orca_home("rewound-summarize-from", |_home| {
        let mut fixture = Fixture::new();
        let (first_id, _) = fixture.append_turn("first", "first reply");
        let first = last_turn(&fixture);
        let (second_id, _) = fixture.append_turn("second", "second reply");
        let second = last_turn(&fixture);
        fixture.append_turn("third", "third reply");
        let third = last_turn(&fixture);
        fixture
            .writer
            .append_session_rewind(summarize_rewind_record(
                &fixture.session_id,
                &second_id,
                "summarize_from",
                2,
                0,
                "summary of the second and third turns",
            ))
            .expect("append summarize_from record");
        assert!(rewound(&fixture).is_empty(), "a summarize removes nothing");

        let (fourth_id, _) = fixture.append_turn("fourth", "fourth reply");
        let fourth = last_turn(&fixture);
        // A truncate that keeps the summary keeps the turns it stands for.
        fixture.append_rewind(&fourth_id, 3);
        let turns = rewound(&fixture);
        assert_eq!(turns.removed, [fourth.clone()].into_iter().collect());

        // A truncate that cuts the summary removes them.
        fixture.append_rewind(&first_id, 0);
        let turns = rewound(&fixture);
        assert_eq!(
            turns.removed,
            [first, second, third, fourth].into_iter().collect()
        );
    });
}

#[test]
fn a_truncate_after_a_summary_of_the_front_keeps_the_summarized_turns() {
    crate::history::with_redirected_orca_home("rewound-summarize-up-to", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("first", "first reply");
        let first = last_turn(&fixture);
        let (second_id, _) = fixture.append_turn("second", "second reply");
        let second = last_turn(&fixture);
        let (third_id, _) = fixture.append_turn("third", "third reply");
        let third = last_turn(&fixture);
        fixture
            .writer
            .append_session_rewind(summarize_rewind_record(
                &fixture.session_id,
                &second_id,
                "summarize_up_to",
                0,
                2,
                "summary of the first turn",
            ))
            .expect("append summarize_up_to record");
        assert!(rewound(&fixture).is_empty(), "a summarize removes nothing");

        // The summary and the second turn stay; the third goes.
        fixture.append_rewind(&third_id, 3);
        let turns = rewound(&fixture);
        assert_eq!(turns.removed, [third].into_iter().collect());
        assert!(!turns.removed.contains(&first) && !turns.removed.contains(&second));
    });
}

#[test]
fn a_second_rewind_after_a_new_turn_removes_both_cuts() {
    crate::history::with_redirected_orca_home("rewound-twice", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_turn("first", "first reply");
        let first = last_turn(&fixture);
        let (second_id, _) = fixture.append_turn("second", "second reply");
        let second = last_turn(&fixture);
        fixture.append_rewind(&second_id, 2);
        let (after_id, _) = fixture.append_turn("after the rewind", "its reply");
        let after = last_turn(&fixture);
        fixture.append_turn("one more", "its reply");
        let more = last_turn(&fixture);

        fixture.append_rewind(&after_id, 2);

        let turns = rewound(&fixture);
        assert_eq!(turns.removed, [second, after, more].into_iter().collect());
        assert!(!turns.removed.contains(&first));
    });
}

#[test]
fn messages_saved_without_turn_ids_remove_nothing() {
    crate::history::with_redirected_orca_home("rewound-no-turn-ids", |_home| {
        let mut fixture = Fixture::new();
        fixture.append_user("first");
        fixture.append_user("second");
        // Messages saved before they carried ids.
        let text = std::fs::read_to_string(&fixture.path).expect("read transcript bytes");
        let old = text
            .lines()
            .map(|line| {
                let mut value: serde_json::Value = serde_json::from_str(line).expect("record");
                if value["type"] == "conversation.message" {
                    let record = value.as_object_mut().expect("record object");
                    record.remove("id");
                    record.remove("turn_id");
                }
                value.to_string() + "\n"
            })
            .collect::<String>();
        std::fs::write(&fixture.path, old).expect("write old transcript");
        assert!(
            !std::fs::read_to_string(&fixture.path)
                .expect("read transcript bytes")
                .contains("\"turn_id\""),
            "saved without turn ids"
        );
        // Such messages can only be cut by the counts of a record that
        // names none.
        fixture.append_rewind("", 1);

        assert_eq!(fixture.transcript().messages.len(), 1, "the rewind applies");
        assert!(rewound(&fixture).is_empty(), "when in doubt, show");
    });
}
