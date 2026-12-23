//! What of the text an undo, a redo, a yank or a vim paste brings back into
//! the input the person did not type.
//!
//! Bringing text back is no typing: what was untyped, such as an MCP
//! prompt's text, comes back untyped, and what the person typed comes back
//! theirs. The input keeps no record of who typed what it brings back, so it
//! is kept here. An undo and a redo bring back a draft the input held
//! before: each draft is kept with its untyped ranges. A yank and vim's `p`
//! put in what was cut or copied: so is each such text. A text is kept as
//! its length and hash alone.

use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;
use std::time::Instant;

use orca_runtime::mentions::MentionBindings;
use ratatui_textarea::TextArea;

use crate::composer_textarea::{
    textarea_cursor_byte_index, textarea_selection_byte_range, textarea_text, textarea_typing_range,
};
use crate::vim::VimState;

/// How many drafts are kept: more than the input's history, which holds 50
/// edits, can bring back.
const MAX_DRAFTS: usize = 256;
/// Past this many texts cut or copied, those nothing holds any more go.
const MAX_COPIES: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Kept {
    text: (usize, u64),
    untyped: Vec<Range<usize>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct UntypedMemory {
    /// The drafts the input held since it last started anew, oldest first.
    drafts: VecDeque<Kept>,
    /// Whether any of them held untyped text.
    held_untyped: bool,
    /// The texts cut or copied that held untyped text, oldest first: one not
    /// here is the person's.
    copies: Vec<Kept>,
    hasher: RandomState,
}

/// The input as an event found it.
pub(crate) struct InputBefore {
    text: String,
    bindings: MentionBindings,
    yank: String,
    register_writes: u64,
    /// Where what a key copies can begin: at the selection, or at the start
    /// of the cursor's line.
    copy_starts: [Option<usize>; 2],
    /// The key vim held, with the input as it is once that key is written.
    held: Option<((char, Instant), HeldKeyWritten)>,
}

/// The input once the key vim held is written in it.
struct HeldKeyWritten {
    text: String,
    replaced: Range<usize>,
    cursor: usize,
    copy_starts: [Option<usize>; 2],
}

/// Where what a key copies of `textarea` can begin.
fn copy_starts(textarea: &TextArea<'_>) -> [Option<usize>; 2] {
    let selection = textarea_selection_byte_range(textarea);
    let line = textarea.lines()[..textarea.cursor().0]
        .iter()
        .map(|line| line.len() + 1)
        .sum();
    [selection.map(|range| range.start), Some(line)]
}

impl InputBefore {
    pub(crate) fn read(
        bindings: &MentionBindings,
        textarea: &TextArea<'_>,
        vim_state: &VimState,
    ) -> Self {
        let held = vim_state.held_key().map(|key| {
            let mut written = textarea.clone();
            written.insert_char(key.0);
            let written = HeldKeyWritten {
                text: textarea_text(&written),
                replaced: textarea_typing_range(textarea),
                cursor: textarea_cursor_byte_index(&written),
                copy_starts: copy_starts(&written),
            };
            (key, written)
        });
        Self {
            text: textarea_text(textarea),
            bindings: bindings.clone(),
            yank: textarea.yank_text(),
            register_writes: vim_state.register_writes().0,
            copy_starts: copy_starts(textarea),
            held,
        }
    }

    /// When the event wrote the key vim held, the input as that key left it:
    /// the key is the person's typing, and what the event did comes after it.
    fn past_held_key(&mut self, bindings: &mut MentionBindings, vim_state: &VimState) {
        let Some((key, written)) = self.held.take() else {
            return;
        };
        if vim_state.held_key() == Some(key) || self.bindings.text() != self.text {
            return;
        }
        self.bindings
            .reconcile_edit(&written.text, Some(written.replaced), written.cursor);
        if bindings.text() == self.text {
            *bindings = self.bindings.clone();
        }
        self.text = written.text;
        self.copy_starts = written.copy_starts;
    }
}

impl UntypedMemory {
    /// Moves `bindings` onto the input as an event of the person's left it.
    /// The change is theirs, read where the cursor is, when the bindings
    /// were for the text the event found; any other, such as text Risso put
    /// in without bindings for it, is not read at the cursor, and what it
    /// puts inside untyped text stays untyped. What they typed or pasted in
    /// place of `replaced` is theirs. Anything else an event puts in, such as
    /// an undo, a redo, a yank or vim's `p`, brings text back, which is no
    /// typing: what was untyped comes back untyped.
    pub(crate) fn after_event(
        &mut self,
        bindings: &mut MentionBindings,
        mut before: InputBefore,
        replaced: Option<Range<usize>>,
        textarea: &TextArea<'_>,
        vim_state: &VimState,
    ) {
        let text = textarea_text(textarea);
        // A key that puts text in puts the held one in with it.
        if replaced.is_none() && text != before.text {
            if before.bindings.text() == before.text {
                self.remember_draft(&before.bindings);
            }
            before.past_held_key(bindings, vim_state);
        }
        let changed = text != before.text;
        let known_before = before.bindings.text() == before.text;
        if changed && known_before {
            self.remember_draft(&before.bindings);
        }
        // The texts a yank and vim's `p` can put in.
        let yank = textarea.yank_text();
        let registers = vim_state.register_texts().collect::<Vec<_>>();
        let held = [registers.as_slice(), &[yank.as_str()]].concat();
        let (writes, register) = vim_state.register_writes();
        let register = register.filter(|_| writes != before.register_writes);
        // Vim's `p` makes the register's text the yank and yanks that.
        let put_in = register.is_none() && text.len() > before.text.len() && yank != before.yank;
        if put_in && let Some(untyped) = self.of_held(&yank, &registers) {
            self.remember_copy(&yank, untyped, &held);
        }
        let mut removed = 0..0;
        if bindings.text() == before.text {
            let typed = replaced.is_some();
            let cursor = textarea_cursor_byte_index(textarea);
            if let Some(edit) = bindings.reconcile_edit(&text, replaced, cursor) {
                removed = edit.removed;
                if !typed {
                    let untyped = self.brought_back(&text, edit.put, &held, || {
                        let mut again = textarea.clone();
                        again.redo() && textarea_text(&again) == before.text
                    });
                    if !untyped.is_empty() {
                        *bindings = std::mem::take(bindings).with_untyped_ranges(untyped);
                    }
                }
            }
        } else {
            bindings.reconcile(&text);
        }
        if changed {
            self.remember_draft(bindings);
        }
        // What a yank or a vim register can put in again, in this draft or a
        // later one, is kept with what of it is untyped.
        if known_before {
            // A line cut whole goes with the line break before it, and of
            // cuts repeated in one go a register holds the last.
            let cut = (!removed.is_empty()).then_some(removed.start);
            let of_copy = |copied: &str| {
                let last_cut = removed.end.checked_sub(copied.len());
                let starts = [cut, cut.map(|start| start + 1), last_cut];
                let starts = starts.into_iter().chain(before.copy_starts).flatten();
                untyped_of_copy(&before.bindings, copied, starts)
            };
            if let Some(register) = register {
                self.remember_copy(register, of_copy(register), &held);
            }
            if !put_in && (yank != before.yank || before.text[removed.clone()] == yank) {
                self.remember_copy(&yank, of_copy(&yank), &held);
            }
        }
        // An input that starts anew, as one after a message is sent, has
        // nothing to undo.
        if changed && text.is_empty() && !textarea.clone().undo() {
            self.start_anew();
        }
    }

    /// Keeps the draft `bindings` are for, with its untyped ranges.
    fn remember_draft(&mut self, bindings: &MentionBindings) {
        let kept = Kept {
            text: self.key(bindings.text()),
            untyped: bindings.untyped_ranges().collect(),
        };
        self.held_untyped |= !kept.untyped.is_empty();
        if self.drafts.back() == Some(&kept) {
            return;
        }
        self.drafts.retain(|draft| draft.text != kept.text);
        if self.drafts.len() == MAX_DRAFTS {
            self.drafts.pop_front();
        }
        self.drafts.push_back(kept);
    }

    /// Keeps `copied`, a text just cut or copied, with its `untyped` ranges.
    /// `held` are the texts a yank or a register can put in now.
    fn remember_copy(&mut self, copied: &str, untyped: Vec<Range<usize>>, held: &[&str]) {
        let text = self.key(copied);
        self.copies.retain(|copy| copy.text != text);
        if untyped.is_empty() {
            return;
        }
        if self.copies.len() == MAX_COPIES {
            let held = held.iter().map(|held| self.key(held)).collect::<Vec<_>>();
            self.copies.retain(|copy| held.contains(&copy.text));
        }
        self.copies.push(Kept { text, untyped });
    }

    /// The untyped ranges of `text` within `put`, which an event brought
    /// back into the input: those it had in an earlier draft, else those of
    /// the one of `held`, the texts a yank or a register can put in, that
    /// `put` is. Any other text is one Risso made for the person's key, such
    /// as a completion, and theirs, but for what `undone`, an undo, makes of
    /// a step the draft only passed through: that is untyped when the draft
    /// ever held untyped text.
    fn brought_back(
        &self,
        text: &str,
        put: Range<usize>,
        held: &[&str],
        undone: impl FnOnce() -> bool,
    ) -> Vec<Range<usize>> {
        if put.is_empty() || (self.copies.is_empty() && !self.held_untyped) {
            return Vec::new();
        }
        let key = self.key(text);
        if let Some(draft) = self.drafts.iter().rev().find(|draft| draft.text == key) {
            return within(&draft.untyped, &put, 0);
        }
        if let Some(untyped) = self.of_held(&text[put.clone()], held) {
            return untyped
                .into_iter()
                .map(|range| range.start + put.start..range.end + put.start)
                .collect();
        }
        if self.held_untyped && undone() {
            return std::iter::once(put).collect();
        }
        Vec::new()
    }

    /// The untyped ranges of `put` when it is one of `held`, or several
    /// times one of them, the longest that fits.
    fn of_held(&self, put: &str, held: &[&str]) -> Option<Vec<Range<usize>>> {
        let (held, places) = held
            .iter()
            .filter_map(|held| Some((*held, made_of(put, held)?)))
            .max_by_key(|(held, _)| held.len())?;
        let key = self.key(held);
        let copy = self.copies.iter().find(|copy| copy.text == key);
        Some(
            places
                .into_iter()
                .flat_map(|at| {
                    copy.into_iter()
                        .flat_map(|copy| &copy.untyped)
                        .map(move |range| range.start + at..range.end + at)
                })
                .collect(),
        )
    }

    /// The input starts anew, with nothing to undo.
    fn start_anew(&mut self) {
        self.drafts = VecDeque::new();
        self.held_untyped = false;
    }

    fn key(&self, text: &str) -> (usize, u64) {
        (text.len(), self.hasher.hash_one(text))
    }
}

/// The untyped ranges of `copied`, a text just cut or copied from the draft
/// `bindings` are for: it began at the first of `starts` it reads at.
/// Nowhere to be found, it is untyped if the draft held untyped text.
fn untyped_of_copy(
    bindings: &MentionBindings,
    copied: &str,
    starts: impl IntoIterator<Item = usize>,
) -> Vec<Range<usize>> {
    let untyped = bindings.untyped_ranges().collect::<Vec<_>>();
    if untyped.is_empty() || copied.is_empty() {
        return Vec::new();
    }
    let start = starts.into_iter().find(|&start| {
        bindings
            .text()
            .get(start..)
            .is_some_and(|text| text.starts_with(copied))
    });
    match start {
        Some(start) => within(&untyped, &(start..start + copied.len()), start),
        None => std::iter::once(0..copied.len()).collect(),
    }
}

/// What of `ranges` lies in `part`, moved `back` bytes back.
fn within(ranges: &[Range<usize>], part: &Range<usize>, back: usize) -> Vec<Range<usize>> {
    ranges
        .iter()
        .map(|range| range.start.max(part.start)..range.end.min(part.end))
        .filter(|range| range.start < range.end)
        .map(|range| range.start - back..range.end - back)
        .collect()
}

/// Where `put` holds `held`, when it is `held` once or, as a count before
/// vim's `p` makes it, several times, with nothing but line breaks before
/// and between.
fn made_of(put: &str, held: &str) -> Option<Vec<usize>> {
    if held.is_empty() {
        return None;
    }
    let mut places = Vec::new();
    let mut next = 0;
    while next < put.len() {
        if put[next..].starts_with(held) {
            places.push(next);
            next += held.len();
        } else if put[next..].starts_with('\n') {
            next += 1;
        } else {
            return None;
        }
    }
    (!places.is_empty()).then_some(places)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str, untyped: &[&str]) -> MentionBindings {
        MentionBindings::new(text).with_untyped_ranges(untyped.iter().map(|piece| {
            let at = text.find(piece).unwrap();
            at..at + piece.len()
        }))
    }

    fn never() -> bool {
        false
    }

    /// An earlier draft comes back as it was: of the text put in, what was
    /// untyped then is, and the same letters the person typed are not.
    #[test]
    fn an_earlier_draft_comes_back_as_it_was() {
        let mut memory = UntypedMemory::default();
        memory.remember_draft(&draft("Tell me. $deploy $review", &["Tell me. $deploy"]));
        memory.remember_draft(&draft("Tell me.", &["Tell me."]));
        assert_eq!(
            memory.brought_back("Tell me. $deploy $review", 8..24, &[], never),
            [8..16]
        );
        memory.start_anew();
        assert!(
            memory
                .brought_back("Tell me. $deploy $review", 8..24, &[], || true)
                .is_empty()
        );
    }

    /// The latest draft that read the same says who typed it.
    #[test]
    fn the_latest_draft_of_a_text_counts() {
        let mut memory = UntypedMemory::default();
        memory.remember_draft(&draft("$lint", &["$lint"]));
        memory.remember_draft(&draft("", &[]));
        memory.remember_draft(&draft("$lint", &[]));
        assert!(memory.brought_back("$lint", 0..5, &[], never).is_empty());
    }

    /// What a yank or a register puts in is untyped where the text was when
    /// it was cut or copied, each time a count puts it in.
    #[test]
    fn a_copy_comes_back_as_it_was_cut() {
        let mut memory = UntypedMemory::default();
        let from = draft("say $deploy now", &["$deploy"]);
        let copied = "y $deploy";
        let untyped = untyped_of_copy(&from, copied, [0, 2]);
        assert_eq!(untyped, [2..9]);
        memory.remember_copy(copied, untyped, &[copied]);
        memory.remember_copy("$review", Vec::new(), &["$review"]);
        let held = ["$review", copied];
        let text = "a:\ny $deploy\ny $deploy";
        assert_eq!(
            memory.brought_back(text, 2..text.len(), &held, never),
            [5..12, 15..22]
        );
        assert!(
            memory
                .brought_back("a $review", 2..9, &held, never)
                .is_empty()
        );
        // Text no register holds, such as a completion's.
        assert!(memory.brought_back("eploy", 0..5, &held, never).is_empty());
        // Cut again from what the person typed, it is theirs.
        memory.remember_copy(copied, Vec::new(), &held);
        assert!(memory.brought_back(copied, 0..9, &held, never).is_empty());
    }

    /// A copy found nowhere in its draft is untyped only if the draft held
    /// untyped text.
    #[test]
    fn a_copy_found_nowhere_is_untyped_beside_untyped_text() {
        assert_eq!(
            untyped_of_copy(&draft("say $deploy", &["say"]), "other", [0, 40]),
            [0..5]
        );
        assert!(untyped_of_copy(&draft("say $deploy", &[]), "other", [0]).is_empty());
    }

    /// An undo to a step the draft only passed through brings back untyped
    /// text if the draft held any; a completion does not.
    #[test]
    fn an_undo_to_an_unknown_draft_is_untyped_beside_untyped_text() {
        let mut memory = UntypedMemory::default();
        assert!(memory.brought_back("ab", 1..2, &[], || true).is_empty());
        memory.remember_draft(&draft("a server's", &["a server's"]));
        assert_eq!(memory.brought_back("ab", 1..2, &[], || true), [1..2]);
        assert!(memory.brought_back("ab", 1..2, &[], never).is_empty());
    }

    /// Past the bounds the oldest draft goes, and of the texts cut or copied
    /// those no register holds.
    #[test]
    fn what_is_kept_is_bounded() {
        let mut memory = UntypedMemory::default();
        memory.remember_copy("held", vec![0..4], &["held"]);
        for index in 0..2 * MAX_COPIES {
            let text = format!("text {index}");
            memory.remember_copy(&text, vec![0..4], &["held", &text]);
            memory.remember_draft(&draft(&text, &[&text]));
        }
        assert!(memory.copies.len() <= MAX_COPIES);
        assert_eq!(memory.drafts.len(), MAX_DRAFTS);
        assert_eq!(memory.brought_back("held", 0..4, &["held"], never), [0..4]);
    }
}
