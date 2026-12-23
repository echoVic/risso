//! A model test of the rows rewinds leave. From fixed seeds it runs turns,
//! turns with a tool, messages given while a turn runs, `/compact`,
//! `/rewind`, Esc, a fork and a reopen through the real runtime. After each
//! step the items the surface keeps, turn by turn, are those of the
//! messages the steps kept: each kept prompt and its reply are there, and
//! nothing of a removed one is. The prompts the conversation in memory
//! holds, and a load of the file, are the last of the kept ones, each with
//! the reply its rows show.

use super::*;
use orca_runtime::surface::SurfaceItem;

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
    Steer,
    Compact,
    Rewind(usize),
    Esc,
    Fork,
    Reopen,
}

impl Step {
    fn pick(seeded: &mut Seeded) -> Self {
        let k = seeded.below(8);
        match seeded.below(13) {
            0..=2 => Self::Turn,
            3 => Self::ToolTurn,
            4 | 5 => Self::Steer,
            6 | 7 => Self::Compact,
            8 | 9 => Self::Rewind(k),
            10 | 11 => Self::Esc,
            _ if k.is_multiple_of(2) => Self::Fork,
            _ => Self::Reopen,
        }
    }
}

/// One message of a person's: its prompt, the rows it showed up to the
/// next one, and the replies they showed. A fork's surface shows only its
/// own turns: there the rows of a copied message are none.
#[derive(Clone, Debug)]
struct Part {
    prompt: String,
    rows: Vec<String>,
    reply: String,
}

/// A turn the steps kept, and the parts of it they kept.
#[derive(Clone, Debug)]
struct KeptTurn {
    turn: String,
    parts: Vec<Part>,
}

struct Model {
    home: std::path::PathBuf,
    harness: Option<AttachedHostedTuiHarness>,
    kept: Vec<KeptTurn>,
    sent: usize,
    compacted: usize,
    trace: String,
}

/// The surface's items, turn by turn, as the rows they show.
fn surface_turns(harness: &AttachedHostedTuiHarness) -> Vec<(String, Vec<String>)> {
    let snapshot = TuiSurfaceActions::new(harness.main().typed_surface())
        .read_snapshot()
        .expect("the surface");
    let mut turns: Vec<(String, Vec<SurfaceItem>)> = Vec::new();
    for item in &snapshot.items {
        let turn = match item {
            SurfaceItem::UserMessage { turn_id, .. }
            | SurfaceItem::AssistantMessage { turn_id, .. }
            | SurfaceItem::AssistantReasoning { turn_id, .. }
            | SurfaceItem::AssistantPlan { turn_id, .. }
            | SurfaceItem::ToolResultMessage { turn_id, .. } => turn_id.to_string(),
            SurfaceItem::SystemMessage { .. } => continue,
        };
        match turns.last_mut() {
            Some((last, items)) if *last == turn => items.push(item.clone()),
            _ => turns.push((turn, vec![item.clone()])),
        }
    }
    turns
        .into_iter()
        .map(|(turn, items)| {
            let rows = crate::surface_projection::history_messages_from_surface_items(
                &items,
                &snapshot.tools,
            );
            (turn, shown(&rows))
        })
        .collect()
}

/// A turn's rows, split where each of the person's messages begins.
fn parts(rows: &[String]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    for row in rows {
        match row.strip_prefix("user: ") {
            Some(prompt) => parts.push(Part {
                prompt: prompt.to_string(),
                rows: vec![row.clone()],
                reply: String::new(),
            }),
            None => match parts.last_mut() {
                Some(part) => {
                    if let Some(reply) = row.strip_prefix("assistant: ") {
                        part.reply.push_str(reply);
                    }
                    part.rows.push(row.clone());
                }
                None => panic!("a row before the turn's prompt: {rows:?}"),
            },
        }
    }
    parts
}

/// The person's prompts a conversation holds, each with the text of the
/// replies after it.
fn prompts_and_replies(messages: &[Message]) -> Vec<(String, String)> {
    let mut said: Vec<(String, String)> = Vec::new();
    for message in messages {
        match message {
            Message::User { content, .. } if is_sent(content) => {
                said.push((content.clone(), String::new()));
            }
            Message::Assistant {
                content: Some(text),
                ..
            } => {
                if let Some((_, reply)) = said.last_mut() {
                    reply.push_str(text.trim());
                }
            }
            _ => {}
        }
    }
    said
}

/// A prompt the model sent.
fn is_sent(text: &str) -> bool {
    text.starts_with("prompt ")
        || text.starts_with("bash echo tool-")
        || text.starts_with("mock_stream_release_marker ")
        || text.starts_with("steer ")
}

impl Model {
    fn new(home: &std::path::Path) -> Self {
        Self {
            home: home.to_path_buf(),
            harness: Some(AttachedHostedTuiHarness::start(compact_config(
                home,
                HistoryMode::Record,
            ))),
            kept: Vec::new(),
            sent: 0,
            compacted: 0,
            trace: String::new(),
        }
    }

    fn harness(&mut self) -> &mut AttachedHostedTuiHarness {
        self.harness.as_mut().expect("an open conversation")
    }

    /// Whether a turn has started the conversation yet.
    fn started(&self) -> bool {
        self.harness
            .as_ref()
            .expect("an open conversation")
            .runtime
            .controller()
            .main_runtime()
            .is_some()
    }

    fn session_id(&self) -> String {
        self.harness
            .as_ref()
            .expect("an open conversation")
            .main()
            .session_id()
            .expect("a saved conversation")
            .to_string()
    }

    /// Closes the conversation and opens it again with `history`. A fork
    /// is made when its first turn starts.
    fn open(&mut self, history: HistoryMode) {
        drop(self.harness.take());
        let fork = matches!(history, HistoryMode::Fork(_));
        let mut opened = AttachedHostedTuiHarness::start(compact_config(&self.home, history));
        if !fork {
            opened.recv_until_timeout(TURN, |event| {
                matches!(event, TuiEvent::HistoryLoaded { .. })
            });
        }
        opened.settle();
        self.harness = Some(opened);
    }

    /// The prompts kept, in order.
    fn kept_prompts(&self) -> Vec<String> {
        self.kept
            .iter()
            .flat_map(|turn| turn.parts.iter().map(|part| part.prompt.clone()))
            .collect()
    }

    /// The turn that ran last, as the surface shows it: its prompts must be
    /// `prompts`. A message given while the turn ran has no row of its own:
    /// its part is the rows after the first reply.
    fn keep_last_turn(&mut self, prompts: &[String]) {
        let trace = self.trace.clone();
        let (turn, rows) = surface_turns(self.harness())
            .pop()
            .unwrap_or_else(|| panic!("no turn is shown after {trace}"));
        let mut parts = parts(&rows);
        if let ([first], [_, steer]) = (parts.as_mut_slice(), prompts) {
            let reply = first
                .rows
                .iter()
                .position(|row| row.starts_with("assistant: "))
                .unwrap_or_else(|| panic!("the steered turn shows no reply: {rows:?}"));
            let rest = first.rows.split_off(reply + 1);
            first.reply = first.rows[reply]["assistant: ".len()..].to_string();
            let steered = Part {
                prompt: steer.clone(),
                reply: rest
                    .iter()
                    .filter_map(|row| row.strip_prefix("assistant: "))
                    .collect(),
                rows: rest,
            };
            parts.push(steered);
        }
        assert_eq!(
            parts.iter().map(|part| &part.prompt).collect::<Vec<_>>(),
            prompts.iter().collect::<Vec<_>>(),
            "the turn's prompts after {trace}: {rows:?}"
        );
        self.kept.push(KeptTurn { turn, parts });
    }

    /// Removes the kept prompt at `at` and all after it.
    fn cut_at(&mut self, at: usize) {
        let mut seen = 0;
        for index in 0..self.kept.len() {
            let parts = self.kept[index].parts.len();
            if at < seen + parts {
                self.kept[index].parts.truncate(at - seen);
                self.kept.truncate(index + 1);
                return;
            }
            seen += parts;
        }
        panic!("no kept prompt {at} after {}", self.trace);
    }

    fn step(&mut self, step: Step) {
        self.sent += 1;
        let n = self.sent;
        if !self.started() && !matches!(step, Step::Turn | Step::ToolTurn | Step::Steer) {
            return;
        }
        match step {
            Step::Turn => {
                let prompt = format!("prompt {n}");
                self.harness().typed_turn(&prompt);
                self.keep_last_turn(&[prompt]);
            }
            Step::ToolTurn => {
                let prompt = format!("bash echo tool-{n}");
                self.harness().typed_turn(&prompt);
                self.keep_last_turn(&[prompt]);
            }
            Step::Steer => {
                let marker = self.home.join(format!("steer-release-{n}"));
                let prompt = format!("mock_stream_release_marker {}", marker.display());
                let steer = format!("steer {n} words");
                let harness = self.harness();
                harness
                    .state
                    .push_message(ChatMessage::User(prompt.clone()));
                harness.send(UserAction::Submit(prompt.clone(), Default::default()));
                harness
                    .recv_until_timeout(TURN, |event| matches!(event, TuiEvent::MessageDelta(_)));
                harness.send(UserAction::SubmitNow {
                    target: Default::default(),
                    prompt: steer.clone(),
                    bindings: Default::default(),
                    images: Default::default(),
                });
                harness.recv_until_timeout(TURN, |event| {
                    matches!(event, TuiEvent::PromptSteered { .. })
                });
                std::fs::write(&marker, "").unwrap();
                harness.recv_until_timeout(TURN, |event| {
                    matches!(event, TuiEvent::SessionCompleted { .. })
                });
                harness.settle();
                self.keep_last_turn(&[prompt, steer]);
            }
            Step::Compact => {
                let harness = self.harness();
                harness.send(UserAction::Compact);
                let event = harness.recv_until_timeout(TURN, |event| {
                    matches!(
                        event,
                        TuiEvent::Compacted { .. }
                            | TuiEvent::Error(_)
                            | TuiEvent::OperationRejected(_)
                    )
                });
                harness.settle();
                // Too little to compact is refused, and changes nothing.
                if let TuiEvent::Compacted {
                    before_messages,
                    after_messages,
                    ..
                } = event
                    && after_messages < before_messages
                {
                    self.compacted += 1;
                }
            }
            Step::Rewind(k) => {
                let trace = self.trace.clone();
                let kept = self.kept_prompts();
                let checkpoints = self.harness().checkpoints();
                let listed: Vec<_> = checkpoints
                    .iter()
                    .map(|checkpoint| checkpoint.prompt_preview.trim_end_matches('…'))
                    .collect();
                assert!(
                    listed.len() == kept.len()
                        && listed
                            .iter()
                            .zip(&kept)
                            .all(|(preview, prompt)| prompt.starts_with(preview)),
                    "/rewind lists {listed:?} where {kept:?} are kept, after {trace}"
                );
                if checkpoints.is_empty() {
                    return;
                }
                let at = k % checkpoints.len();
                let target = checkpoints[at].clone();
                let harness = self.harness();
                harness.send(UserAction::RewindToCheckpoint {
                    target: target.message_id.clone(),
                    mode: RewindMode::Conversation,
                    dry_run: false,
                });
                let outcome = match harness.recv_until_timeout(TURN, |event| {
                    matches!(
                        event,
                        TuiEvent::RewindCompleted(_) | TuiEvent::RewindFailed(_)
                    )
                }) {
                    TuiEvent::RewindCompleted(outcome) => outcome,
                    other => panic!("the rewind failed after {trace}: {other:?}"),
                };
                assert_eq!(
                    outcome.user_ordinal, target.ordinal,
                    "the rule names the message as /rewind lists it, after {trace}"
                );
                harness.settle();
                self.cut_at(at);
            }
            Step::Esc => {
                let kept = self.kept_prompts();
                let Some(last) = kept.last() else {
                    return;
                };
                let trace = self.trace.clone();
                assert_eq!(&self.harness().escapes(), last, "Esc after {trace}");
                self.cut_at(kept.len() - 1);
            }
            Step::Fork => {
                let id = self.session_id();
                self.open(HistoryMode::Fork(id));
                let prompt = format!("prompt {n} in a fork");
                self.harness().typed_turn(&prompt);
                for part in self.kept.iter_mut().flat_map(|turn| &mut turn.parts) {
                    part.rows.clear();
                }
                self.keep_last_turn(&[prompt]);
            }
            Step::Reopen => {
                let id = self.session_id();
                self.open(HistoryMode::Resume(id));
            }
        }
    }

    /// What must agree after each step: the surface's rows, turn by turn,
    /// are those of the kept messages; the conversation in memory equals a
    /// load of the file, and holds the last kept prompts with the replies
    /// their rows show.
    fn check(&mut self) {
        let trace = self.trace.clone();
        if !self.started() {
            return;
        }
        let surface = surface_turns(self.harness());
        let expected: Vec<(String, Vec<String>)> = self
            .kept
            .iter()
            .filter(|turn| turn.parts.iter().any(|part| !part.rows.is_empty()))
            .map(|turn| {
                (
                    turn.turn.clone(),
                    turn.parts
                        .iter()
                        .flat_map(|part| part.rows.clone())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(surface, expected, "the surface's rows after {trace}");

        let memory = prompts_and_replies(
            &self
                .harness()
                .main()
                .snapshot()
                .expect("the conversation")
                .conversation()
                .messages,
        );
        let loaded = prompts_and_replies(
            &orca_runtime::history::load_session(&self.session_id())
                .expect("the saved conversation")
                .messages,
        );
        assert_eq!(memory, loaded, "memory, then loaded, after {trace}");
        let kept: Vec<&Part> = self.kept.iter().flat_map(|turn| &turn.parts).collect();
        assert!(
            memory.len() <= kept.len(),
            "memory holds {memory:?} where {kept:?} are kept, after {trace}"
        );
        for ((prompt, reply), part) in memory.iter().zip(&kept[kept.len() - memory.len()..]) {
            assert_eq!(
                (prompt, reply),
                (&part.prompt, &part.reply),
                "memory holds the last kept prompts, with the replies they show, after {trace}"
            );
        }
    }
}

/// Eight fixed seeds of twelve steps each, with forks, reopens, messages
/// given while a turn ran, and `/compact`s that shortened the conversation.
/// Before, two failed: after `/compact` and Esc, `/rewind` still listed the
/// message Esc took back (seed 42), and the rows of a turn that ran a tool
/// stayed (seed 46).
#[test]
fn the_surface_keeps_the_rows_of_the_kept_messages_after_every_step() {
    let mut compacted = 0;
    for seed in 40..=47_u64 {
        with_orca_home(|home| {
            let mut seeded = Seeded(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut model = Model::new(home);
            model.trace = format!("seed {seed}:");
            for _ in 0..12 {
                let step = Step::pick(&mut seeded);
                model.trace.push_str(&format!(" {step:?}"));
                model.step(step);
                model.check();
            }
            compacted += model.compacted;
        });
    }
    assert!(compacted > 0, "no seed compacted the conversation");
}
