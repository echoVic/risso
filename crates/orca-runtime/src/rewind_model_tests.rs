//! A model test of the saved conversation and its rewinds. From fixed seeds
//! it runs sequences of steps (turns a person starts, turns an alarm starts,
//! messages given while a turn runs, `/compact`, automatic compaction,
//! `/rewind`'s two summaries and its cut, `Esc`, a fork, quitting and
//! resuming) on a saved conversation with the mock provider. After each
//! step the conversation in memory must equal a load of the file, and each
//! message `/rewind` lists must be one a rewind can cut. A person's turns
//! are typed whole, in part (the rest attached), or not at all (an MCP
//! prompt): `/rewind` and `Esc` must give back what was typed, or all of a
//! message nobody typed, marked so.

use std::collections::HashMap;
use std::path::Path;

use orca_core::config::{HistoryMode, ProviderKind, RunConfig};
use orca_core::conversation::{Conversation, Message, RestoredPrompt, TypedParts, restored_prompt};
use orca_core::rewind::RewindMode;

use crate::controller::{
    ControllerRunOptions, ThreadTurnExecutor, ThreadTurnPromptPlacement, ThreadTurnRequest,
};
use crate::history::{TestOrcaHomeGuard, redirect_test_orca_home};
use crate::lifecycle::ThreadSteerHandle;
use crate::runtime_lifecycle::RuntimeSessionLifecycle;
use crate::session::InteractiveSession;
use crate::thread_store::read_effective_user_messages;

/// A small, fixed random source: xorshift64.
struct Seeded(u64);

impl Seeded {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Turn,
    ToolTurn,
    AlarmTurn,
    Steer,
    Compact,
    AutomaticCompaction,
    SummarizeFrom(usize),
    SummarizeUpTo(usize),
    Rewind(usize),
    Esc,
    Fork,
    QuitAndResume,
}

impl Step {
    fn pick(seeded: &mut Seeded) -> Self {
        let k = seeded.below(8);
        match seeded.below(16) {
            0..=2 => Self::Turn,
            3 => Self::ToolTurn,
            4 => Self::AlarmTurn,
            5 => Self::Steer,
            6 => Self::Compact,
            7 => Self::AutomaticCompaction,
            8 => Self::SummarizeFrom(k),
            9 => Self::SummarizeUpTo(k),
            10 | 11 => Self::Rewind(k),
            12 | 13 => Self::Esc,
            14 => Self::Fork,
            _ => Self::QuitAndResume,
        }
    }
}

/// A saved conversation in a throwaway Risso home, and the session that
/// holds it live.
struct Model {
    _home: tempfile::TempDir,
    _home_guard: TestOrcaHomeGuard,
    cwd: tempfile::TempDir,
    config: RunConfig,
    session: InteractiveSession,
    lifecycle: RuntimeSessionLifecycle,
    turns: usize,
    /// What a person typed of each prompt sent, by its text.
    typed: HashMap<String, Option<TypedParts>>,
    /// Automatic compactions that shortened the conversation.
    compacted: usize,
    /// The seed and the steps so far, for failure messages.
    trace: String,
}

impl Model {
    fn new() -> Self {
        let home = tempfile::tempdir().expect("a Risso home");
        let home_guard = redirect_test_orca_home(home.path());
        let cwd = tempfile::tempdir().expect("a workspace");
        std::fs::write(cwd.path().join("notes.txt"), "notes\n").expect("a file to read");
        let mut config = RunConfig {
            provider: ProviderKind::Mock,
            ..RunConfig::default()
        };
        config.cwd = Some(cwd.path().to_path_buf());
        config.history_mode = HistoryMode::Record;
        let session =
            InteractiveSession::new_with_preloaded(&config, "model", None).expect("a session");
        Self {
            _home: home,
            _home_guard: home_guard,
            cwd,
            config,
            session,
            lifecycle: RuntimeSessionLifecycle::new("rewind-model"),
            turns: 0,
            typed: HashMap::new(),
            compacted: 0,
            trace: String::new(),
        }
    }

    fn session_id(&self) -> String {
        self.session
            .session_id()
            .expect("a saved session")
            .to_string()
    }

    /// A session opened on the saved conversation `session_id`.
    fn open(&self, history_mode: HistoryMode) -> (InteractiveSession, RunConfig) {
        let mut config = self.config.clone();
        config.history_mode = history_mode;
        let session = InteractiveSession::new_with_preloaded(&config, "model", None)
            .unwrap_or_else(|error| panic!("cannot open after {}: {error}", self.trace));
        (session, config)
    }

    fn run(&mut self, request: ThreadTurnRequest) {
        ThreadTurnExecutor::new(&self.config, &mut self.session, &mut self.lifecycle)
            .run_request(&request, std::io::sink())
            .expect("the turn ran");
    }

    fn prompt(&mut self) -> String {
        self.turns += 1;
        format!("prompt {} {}", self.turns, "words ".repeat(400))
    }

    /// The listed message at `k`, wrapping around, if any is listed.
    fn listed(&self, k: usize) -> Option<String> {
        let listed = read_effective_user_messages(self.path()).expect("the list");
        (!listed.is_empty()).then(|| listed[k % listed.len()].message_id.clone())
    }

    fn path(&self) -> &Path {
        self.session.writer_path().expect("a saved session")
    }

    fn step(&mut self, step: Step) {
        let options = ControllerRunOptions::default();
        match step {
            Step::Turn => {
                let prompt = self.prompt();
                // Typed whole, in part (the words attached), or not at all.
                let typed = match self.turns % 3 {
                    0 => Some(TypedParts::none()),
                    1 => Some(TypedParts::one(0..prompt.find(" words").unwrap_or(0))),
                    _ => None,
                };
                self.typed.insert(prompt.clone(), typed.clone());
                self.run(
                    ThreadTurnRequest::new(&prompt)
                        .with_typed_parts(typed)
                        .with_options(options),
                );
            }
            Step::ToolTurn => {
                self.prompt();
                self.run(ThreadTurnRequest::new("read notes.txt").with_options(options));
            }
            Step::AlarmTurn => self.run(
                ThreadTurnRequest::new(crate::runtime_host::ALARM_WAKE_PROMPT)
                    .with_prompt_placement(ThreadTurnPromptPlacement::PinnedUser)
                    .with_started_by_person(false)
                    .with_options(options),
            ),
            Step::Steer => {
                // Given once the model asked for the tool: the runtime takes
                // it in after the tool's result.
                let steer = ThreadSteerHandle::default();
                let text = format!("{} given while the tool ran", self.prompt());
                let given = steer.clone();
                let once = std::sync::atomic::AtomicBool::new(false);
                let observer = move |event: &orca_core::event_schema::EventEnvelope| {
                    if event.event_type
                        == orca_core::event_schema::EventType::ModelResponseCompleted
                        && !once.swap(true, std::sync::atomic::Ordering::Relaxed)
                    {
                        given.push(text.clone());
                    }
                    Ok(())
                };
                self.run(
                    ThreadTurnRequest::new("read notes.txt")
                        .with_steer_handle(steer)
                        .with_event_observer(std::sync::Arc::new(observer))
                        .with_options(options),
                );
            }
            Step::Compact => {
                let id = self.session_id();
                let identity = crate::session::ManualCompactionPersistenceIdentity {
                    operation_id: crate::runtime_surface::SurfaceOperationId::try_from_bytes(
                        *uuid::Uuid::now_v7().as_bytes(),
                    )
                    .expect("a v7 id"),
                    snapshot_id: uuid::Uuid::now_v7().to_string(),
                };
                let cwd = self.cwd.path().to_path_buf();
                let mut config = self.config.clone();
                config.model_runtime.auto_compact_token_limit = Some(600);
                config.model_runtime.soft_compact_token_limit = Some(300);
                // Too little to compact is refused, and changes nothing.
                let _ = self.session.compact(
                    &config,
                    &cwd,
                    &crate::extension::ExtensionData::new(&id),
                    &orca_core::cancel::CancelToken::new(),
                    |_| Ok(identity),
                );
            }
            Step::AutomaticCompaction => {
                let saved = self.config.model_runtime;
                self.config.model_runtime.auto_compact_token_limit = Some(600);
                self.config.model_runtime.soft_compact_token_limit = Some(300);
                let prompt = format!("{} {}", self.prompt(), "more words ".repeat(120));
                let before = self.session.conversation().messages.len();
                self.run(ThreadTurnRequest::new(&prompt).with_options(options));
                self.config.model_runtime = saved;
                if self.session.conversation().messages.len() < before {
                    self.compacted += 1;
                }
            }
            Step::SummarizeFrom(k) | Step::SummarizeUpTo(k) | Step::Rewind(k) => {
                let mode = match step {
                    Step::SummarizeFrom(_) => RewindMode::SummarizeFrom,
                    Step::SummarizeUpTo(_) => RewindMode::SummarizeUpTo,
                    _ => RewindMode::Conversation,
                };
                if let Some(id) = self.listed(k) {
                    // A summary with nothing to summarize is refused, and
                    // changes nothing.
                    let _ = self
                        .session
                        .rewind_to_checkpoint(&self.config, &id, mode, false);
                }
            }
            Step::Esc => {
                // What the message in memory gives back.
                let expected = self
                    .session
                    .conversation()
                    .messages
                    .iter()
                    .rev()
                    .find(|message| message.sent_by_person(crate::runtime_host::written_by_risso))
                    .and_then(|message| match message {
                        Message::User { content, typed, .. } => {
                            Some(restored_prompt(content, typed.as_ref()))
                        }
                        _ => None,
                    });
                let given = self
                    .session
                    .take_back_last_message(&self.config)
                    .expect("Esc");
                assert_eq!(given, expected, "Esc after {}", self.trace);
            }
            Step::Fork => {
                let (fork, config) = self.open(HistoryMode::Fork(self.session_id()));
                self.session = fork;
                self.config.history_mode = config.history_mode;
            }
            Step::QuitAndResume => {
                let (resumed, config) = self.open(HistoryMode::Resume(self.session_id()));
                self.session = resumed;
                self.config.history_mode = config.history_mode;
            }
        }
    }

    /// What must agree after each step: the live conversation equals a
    /// load of the file, and each listed message can be cut.
    fn check(&mut self) {
        let trace = &self.trace;
        let live = view(self.session.conversation());
        let (loaded, _) = self.open(HistoryMode::Resume(self.session_id()));
        assert_eq!(
            live,
            view(loaded.conversation()),
            "live, then loaded, after {trace}"
        );
        drop(loaded);
        for listed in read_effective_user_messages(self.path()).expect("the list") {
            let outcome = self
                .session
                .rewind_to_checkpoint(
                    &self.config,
                    &listed.message_id,
                    RewindMode::Conversation,
                    true,
                )
                .unwrap_or_else(|error| {
                    panic!("listed {listed:?} cannot be cut after {trace}: {error}")
                });
            let typed = self.typed.get(&listed.prompt).cloned().flatten();
            let expected = restored_prompt(&listed.prompt, typed.as_ref());
            assert_eq!(
                outcome.prompt.map(|text| RestoredPrompt {
                    text,
                    untyped: outcome.prompt_untyped,
                }),
                Some(expected),
                "a cut at a listed message gives back what was typed of it, after {trace}"
            );
        }
    }
}

/// The conversation as the model reads it, message by message: each role,
/// each text (its start, and a hash of the whole), tool calls by name, a
/// tool's result by its call, and the summaries.
fn view(conversation: &Conversation) -> Vec<String> {
    let start = |text: &str| {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let start = text.chars().take(48).collect::<String>();
        format!("{start}… ({:x})", hasher.finish())
    };
    let summary = &conversation.summary;
    let summaries = [
        conversation
            .rolling_summary
            .as_deref()
            .map(|text| format!("rolling summary: {}", start(text))),
        summary
            .baseline
            .as_deref()
            .map(|text| format!("summary baseline: {}", start(text))),
    ];
    summaries
        .into_iter()
        .flatten()
        .chain(
            summary
                .deltas
                .iter()
                .map(|text| format!("summary delta: {}", start(text))),
        )
        .chain(
            conversation
                .messages
                .iter()
                .filter_map(|message| match message {
                    Message::System {
                        content,
                        pinned: true,
                        ..
                    } => Some(format!("summary: {}", start(content))),
                    Message::System { .. } => None,
                    Message::User {
                        content, pinned, ..
                    } => Some(format!("user (pinned {pinned}): {}", start(content))),
                    Message::Assistant {
                        content,
                        tool_calls,
                        ..
                    } => Some(format!(
                        "assistant: {} {:?}",
                        start(content.as_deref().unwrap_or_default()),
                        tool_calls
                            .iter()
                            .map(|call| call.function_name.as_str())
                            .collect::<Vec<_>>()
                    )),
                    Message::Tool { tool_call_id, .. } => Some(format!("tool: {tool_call_id}")),
                }),
        )
        .collect()
}

/// Eight fixed seeds of fourteen steps each. Among them, one makes an
/// automatic compaction; before rewinds were placed in the list the loader
/// builds, four failed: a file that no longer opened, two loads that gave
/// other messages than the live conversation, and a summary in another
/// place.
#[test]
fn the_live_conversation_is_the_saved_one_after_every_step() {
    let mut compacted = 0;
    for seed in 30..=37_u64 {
        let mut seeded = Seeded(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut model = Model::new();
        model.trace = format!("seed {seed}:");
        for _ in 0..14 {
            let step = Step::pick(&mut seeded);
            model.trace.push_str(&format!(" {step:?}"));
            model.step(step);
            model.check();
        }
        compacted += model.compacted;
    }
    assert!(compacted > 0, "no seed made an automatic compaction");
}
