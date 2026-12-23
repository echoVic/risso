//! A model test of the saved conversation and its rewinds. From fixed seeds,
//! and in fixed scripts, it runs sequences of steps (turns a person starts,
//! turns an alarm starts, messages given while a turn runs, `/compact`,
//! automatic compaction, `/rewind`'s two summaries and its cut, `Esc`, a
//! fork, quitting and resuming) on a saved conversation with the mock
//! provider. After each step the conversation in memory must equal a load
//! of the file, and each message `/rewind` lists must be one a rewind can
//! cut. A person's turns are typed whole, in part (the rest attached), or
//! not at all (an MCP prompt): `/rewind` and `Esc` must give back what was
//! typed, or all of a message nobody typed, marked so.
//!
//! The test also keeps its own account of what the conversation must hold,
//! worked out from the steps alone: which messages are kept, how many
//! summaries `/rewind` wrote stand in it, and whether a compaction's summary
//! is still there. Comparing the live conversation with a load cannot see a
//! loss on both sides; the account can. Each summary must be made, or be
//! refused for the reason the account gives.

use std::collections::HashMap;
use std::path::Path;

use orca_core::config::{HistoryMode, ProviderKind, RunConfig};
use orca_core::conversation::{
    Conversation, Message, RestoredPrompt, TypedParts, is_rewindable_user_prompt, restored_prompt,
};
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

/// The last listed message, for a step that cuts at one.
const LAST: usize = usize::MAX;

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
    /// How each compaction the account has taken in was made.
    compactions: Vec<String>,
    /// What the conversation must hold.
    account: Account,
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
            compactions: Vec::new(),
            account: Account::new(),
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

    /// The listed message at `k`, wrapping around, or the last for
    /// [`LAST`], if any is listed.
    fn listed(&self, k: usize) -> Option<String> {
        let listed = read_effective_user_messages(self.path()).expect("the list");
        let at = match k {
            LAST => listed.len().checked_sub(1)?,
            k => k % listed.len().max(1),
        };
        listed.get(at).map(|message| message.message_id.clone())
    }

    /// How each compaction saved in the file the session writes was made.
    fn saved_compactions(&self) -> Vec<String> {
        std::fs::read_to_string(self.path())
            .expect("the file")
            .lines()
            .filter(|line| line.contains(r#""type":"context.manual_compaction_snapshot""#))
            .map(|line| {
                let record = serde_json::from_str::<serde_json::Value>(line).expect("a record");
                record["strategy"].as_str().expect("a strategy").to_string()
            })
            .collect()
    }

    fn path(&self) -> &Path {
        self.session.writer_path().expect("a saved session")
    }

    fn step(&mut self, step: Step) {
        self.run_step(step);
        match step {
            Step::Fork => {
                let path = self.path().to_path_buf();
                self.account.forked(&path);
                self.compactions = self.saved_compactions();
            }
            Step::QuitAndResume => {}
            _ => {
                let path = self.path().to_path_buf();
                self.account.sent(&path);
                let compactions = self.saved_compactions();
                for strategy in compactions.iter().skip(self.compactions.len()) {
                    // A compaction that did not summarize keeps the summary
                    // there was.
                    let summarized = strategy == "remote_summary";
                    self.account
                        .compacted(self.session.conversation(), summarized);
                }
                self.compactions = compactions;
            }
        }
    }

    fn run_step(&mut self, step: Step) {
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
                let Some(id) = self.listed(k) else {
                    return;
                };
                let expected = match mode {
                    RewindMode::Conversation => Expected::Done,
                    _ => self.account.summary(&id, mode),
                };
                let outcome = self
                    .session
                    .rewind_to_checkpoint(&self.config, &id, mode, false);
                let trace = &self.trace;
                match (&expected, &outcome) {
                    (Expected::Done, Ok(_)) => self.account.apply(&id, mode),
                    (Expected::Refused(why), Err(error)) if error.to_string().contains(why) => {}
                    _ => panic!(
                        "{mode:?} at {id}: expected {expected:?}, got {outcome:?}, after {trace}"
                    ),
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
                self.account.esc();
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
        self.account
            .check(self.session.conversation(), &format!("live, after {trace}"));
        self.account
            .check(loaded.conversation(), &format!("loaded, after {trace}"));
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

/// A message `/rewind` lists, as the account knows it.
#[derive(Clone, Debug)]
struct Unit {
    text: String,
    /// A person gave it, so `Esc` can take it back.
    by_person: bool,
}

/// One part of a conversation the account holds, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    /// A message, as it was sent.
    Sent(usize),
    /// A message a compaction kept.
    Kept(usize),
    /// A summary `/rewind` wrote.
    Summary,
}

impl Part {
    fn unit(self) -> Option<usize> {
        match self {
            Self::Sent(unit) | Self::Kept(unit) => Some(unit),
            Self::Summary => None,
        }
    }
}

/// A conversation the account holds: its parts, and whether a compaction's
/// summary stands in front of them for what came before.
#[derive(Clone, Debug, Default)]
struct Held {
    parts: Vec<Part>,
    rolling: bool,
}

/// What a step should do.
#[derive(Debug)]
enum Expected {
    Done,
    /// Refused, with a reason that says this.
    Refused(&'static str),
}

/// What the conversation must hold, worked out from the steps alone.
struct Account {
    units: Vec<Unit>,
    /// The unit of each saved message id.
    ids: HashMap<String, usize>,
    /// The conversation as it was before each compaction still in effect,
    /// then as it is.
    lists: Vec<Held>,
    /// The compactions that summarized.
    summarized: usize,
}

impl Account {
    fn new() -> Self {
        Self {
            units: Vec::new(),
            ids: HashMap::new(),
            lists: vec![Held::default()],
            summarized: 0,
        }
    }

    fn held(&self) -> &Held {
        self.lists.last().expect("a conversation")
    }

    fn held_mut(&mut self) -> &mut Held {
        self.lists.last_mut().expect("a conversation")
    }

    /// Takes in the messages the list has that the account does not know:
    /// those a step sent.
    fn sent(&mut self, path: &Path) {
        for listed in read_effective_user_messages(path).expect("the list") {
            if self.ids.contains_key(&listed.message_id) {
                continue;
            }
            let unit = self.units.len();
            self.units.push(Unit {
                by_person: listed.prompt != crate::runtime_host::ALARM_WAKE_PROMPT,
                text: listed.prompt,
            });
            self.ids.insert(listed.message_id, unit);
            self.held_mut().parts.push(Part::Sent(unit));
        }
    }

    /// The conversation a compaction left, `conversation`: what it kept of
    /// the messages, and its summary in front for the rest. Which messages
    /// it keeps is its own choice, so the account reads it.
    fn compacted(&mut self, conversation: &Conversation, summarized: bool) {
        let mut left = self
            .held()
            .parts
            .iter()
            .filter_map(|part| part.unit())
            .collect::<Vec<_>>();
        let mut parts = Vec::new();
        // From the end, so that of messages with the same text, the later
        // kept is the later sent.
        for message in conversation.messages.iter().rev() {
            match message {
                Message::System { pinned: true, .. } => parts.push(Part::Summary),
                Message::User {
                    content,
                    images,
                    pinned,
                    ..
                } if is_rewindable_user_prompt(content, images, *pinned) => {
                    let at = left
                        .iter()
                        .rposition(|unit| self.units[*unit].text == *content)
                        .unwrap_or_else(|| panic!("a compaction kept {}", short(content)));
                    parts.push(Part::Kept(left.remove(at)));
                }
                _ => {}
            }
        }
        parts.reverse();
        let rolling = summarized || self.held().rolling;
        self.summarized += usize::from(summarized);
        self.lists.push(Held { parts, rolling });
    }

    /// Where the message saved as `id` was sent: the conversation, and its
    /// place in it.
    fn place(&self, id: &str) -> (usize, usize) {
        let unit = self.ids[id];
        self.lists
            .iter()
            .enumerate()
            .rev()
            .find_map(|(list, held)| {
                let at = held
                    .parts
                    .iter()
                    .position(|part| *part == Part::Sent(unit))?;
                Some((list, at))
            })
            .unwrap_or_else(|| panic!("listed {id} is in no conversation the account holds"))
    }

    /// What a summary at the message saved as `id` should do.
    fn summary(&self, id: &str, mode: RewindMode) -> Expected {
        let (list, at) = self.place(id);
        if list + 1 < self.lists.len() {
            return Expected::Refused("from before the conversation was compacted");
        }
        if mode == RewindMode::SummarizeUpTo && at == 0 && !self.held().rolling {
            return Expected::Refused("nothing to summarize");
        }
        Expected::Done
    }

    /// A rewind at the message saved as `id` that was done. A cut at a
    /// message from before a compaction brings back the conversation as
    /// it was when the message was sent.
    fn apply(&mut self, id: &str, mode: RewindMode) {
        let (list, at) = self.place(id);
        self.lists.truncate(list + 1);
        let held = self.held_mut();
        match mode {
            RewindMode::SummarizeFrom => {
                held.parts.truncate(at);
                held.parts.push(Part::Summary);
            }
            RewindMode::SummarizeUpTo => {
                // The summary stands for all before the message, the
                // compaction's summary and earlier ones included.
                let parts = std::iter::once(Part::Summary)
                    .chain(held.parts[at..].iter().copied())
                    .collect();
                self.lists = vec![Held {
                    parts,
                    rolling: false,
                }];
            }
            _ => held.parts.truncate(at),
        }
    }

    /// `Esc`: takes back the last message a person gave in the conversation
    /// as it is, and what came after it.
    fn esc(&mut self) {
        let units = &self.units;
        let held = self.lists.last_mut().expect("a conversation");
        if let Some(at) = held
            .parts
            .iter()
            .rposition(|part| part.unit().is_some_and(|unit| units[unit].by_person))
        {
            held.parts.truncate(at);
        }
    }

    /// A fork of the conversation as it is, saved at `path`: it copies the
    /// messages, under new ids, with the compaction's summary.
    fn forked(&mut self, path: &Path) {
        let held = self.held().clone();
        let units = held
            .parts
            .iter()
            .filter_map(|part| part.unit())
            .collect::<Vec<_>>();
        let listed = read_effective_user_messages(path).expect("the fork's list");
        assert_eq!(
            listed.len(),
            units.len(),
            "the fork lists the messages it copied"
        );
        self.ids = listed
            .into_iter()
            .zip(units)
            .map(|(listed, unit)| {
                assert_eq!(listed.prompt, self.units[unit].text, "the fork's list");
                (listed.message_id, unit)
            })
            .collect();
        let parts = held
            .parts
            .iter()
            .map(|part| match *part {
                Part::Kept(unit) => Part::Sent(unit),
                other => other,
            })
            .collect();
        self.lists = vec![Held {
            parts,
            rolling: held.rolling,
        }];
    }

    /// `conversation` holds what the account says.
    fn check(&self, conversation: &Conversation, when: &str) {
        let held = self.held();
        let expected = held
            .parts
            .iter()
            .filter_map(|part| part.unit())
            .map(|unit| short(&self.units[unit].text))
            .collect::<Vec<_>>();
        let found = conversation
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::User {
                    content,
                    images,
                    pinned,
                    ..
                } if is_rewindable_user_prompt(content, images, *pinned) => Some(short(content)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(found, expected, "the messages kept, {when}");
        let summaries = conversation
            .messages
            .iter()
            .filter(|message| matches!(message, Message::System { pinned: true, .. }))
            .count();
        let expected = held
            .parts
            .iter()
            .filter(|part| **part == Part::Summary)
            .count();
        assert_eq!(summaries, expected, "the summaries /rewind wrote, {when}");
        let summary = &conversation.summary;
        assert_eq!(
            summary.baseline.is_some() || !summary.deltas.is_empty(),
            held.rolling,
            "the compaction's summary, {when}"
        );
    }
}

/// The first three words of `text`.
fn short(text: &str) -> String {
    text.split(' ').take(3).collect::<Vec<_>>().join(" ")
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

/// Fixed scripts: turns after `/compact` before each kind of cut, at a
/// message sent after it and at ones from before it, and forks of
/// compacted conversations, cut in their turn.
#[test]
fn the_account_holds_after_cuts_that_follow_a_compaction() {
    use Step::*;

    let compacted: [Step; 6] = [Turn, Turn, Turn, Turn, Compact, Turn];
    let after: &[&[Step]] = &[
        &[Turn, SummarizeFrom(LAST)],
        &[Turn, SummarizeUpTo(LAST)],
        &[Turn, Rewind(LAST)],
        &[Turn, Esc],
        &[Turn, SummarizeFrom(2)],
        &[Turn, SummarizeUpTo(2)],
        &[Turn, Rewind(2)],
        &[Turn, Rewind(2), Turn, Rewind(3)],
        &[Fork, Esc],
        &[Fork, Esc, Esc],
        &[Fork, Turn, Rewind(LAST)],
        &[Fork, Turn, Rewind(0)],
        &[Fork, Turn, SummarizeFrom(LAST)],
        &[Fork, Turn, SummarizeUpTo(LAST)],
        &[Fork, QuitAndResume, Esc],
    ];
    for script in after {
        let mut model = Model::new();
        model.trace = "script:".to_string();
        for step in compacted.iter().chain(script.iter()) {
            model.trace.push_str(&format!(" {step:?}"));
            model.step(*step);
            model.check();
        }
        assert!(
            model.account.summarized > 0,
            "the script's compaction summarized: {}",
            model.trace
        );
    }
}
