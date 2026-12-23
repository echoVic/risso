//! What of the text an undo, a redo, a yank or a vim paste brings back into
//! the input the person did not type.
//!
//! Bringing text back is no typing: text that was untyped in the draft, such
//! as an MCP prompt's, comes back untyped, a piece of it too. The input keeps
//! no record of where what it brings back came from, so the untyped strings
//! the draft held are kept here: each one an edit of the person's took from
//! it, and those it holds when the text comes back. What is brought back is
//! untyped where it holds one of them, lies inside one, or begins or ends
//! with a piece of one.

use std::ops::Range;

use orca_runtime::mentions::PlacedEdit;

/// At most this many untyped strings removed from a draft are kept.
pub(crate) const MAX_REMEMBERED: usize = 64;
/// At most this many bytes of them, together: as much as one message holds.
pub(crate) const MAX_REMEMBERED_BYTES: usize = 1 << 20;

#[derive(Clone, Debug, Default)]
pub(crate) struct UntypedMemory {
    removed: Vec<String>,
    bytes: usize,
    /// More was removed than is kept: all that is brought back is untyped,
    /// until the input starts anew.
    overflowed: bool,
    /// Where the last edit, which took untyped text alone, took it, and the
    /// string that holds it: a removal right next to it, as Backspace or
    /// Delete held down makes, adds to that string.
    last_removal: Option<(usize, usize)>,
}

impl UntypedMemory {
    /// Keeps the untyped text `edit`, one of the person's, took.
    pub(crate) fn remember(&mut self, edit: &PlacedEdit) {
        let taken_alone = edit.put.is_empty()
            && matches!(edit.removed_untyped.as_slice(), [piece] if piece.len() == edit.removed.len());
        let last_removal = self.last_removal.take();
        if taken_alone
            && !self.overflowed
            && let Some((at, index)) = last_removal
            && (edit.removed.end == at || edit.removed.start == at)
        {
            let piece = &edit.removed_untyped[0];
            if self.bytes + piece.len() > MAX_REMEMBERED_BYTES {
                self.overflow();
                return;
            }
            if edit.removed.end == at {
                self.removed[index].insert_str(0, piece);
            } else {
                self.removed[index].push_str(piece);
            }
            self.bytes += piece.len();
            self.last_removal = Some((edit.removed.start, index));
            return;
        }
        let mut index = None;
        for piece in &edit.removed_untyped {
            index = self.add(piece.clone());
        }
        if taken_alone && let Some(index) = index {
            self.last_removal = Some((edit.removed.start, index));
        }
    }

    /// The ranges of `put`, text brought back, that are untyped: where it
    /// holds a string untyped in the draft, removed or still in `present`,
    /// lies inside one, or begins or ends with a piece of one.
    pub(crate) fn untyped_in(&self, put: &str, present: &[String]) -> Vec<Range<usize>> {
        if put.is_empty() {
            return Vec::new();
        }
        if self.overflowed {
            return all_of(put.len());
        }
        let mut untyped = Vec::new();
        for known in self.removed.iter().chain(present) {
            if !held_in(put, known, &mut untyped) {
                return all_of(put.len());
            }
        }
        untyped
    }

    /// A vim register was written with `copied`: what it holds of the
    /// draft's untyped text, still in it as `present`, is kept, so that it
    /// comes back untyped in this draft or a later one. A piece already
    /// kept, such as one a removal just took, is not kept twice.
    pub(crate) fn remember_copied(&mut self, present: &[String], copied: &str) {
        let mut pieces = Vec::new();
        for known in present {
            let mut untyped = Vec::new();
            if held_in(copied, known, &mut untyped) {
                pieces.extend(untyped.into_iter().map(|range| copied[range].to_string()));
            } else {
                pieces.push(copied.to_string());
            }
        }
        for piece in pieces {
            if self.untyped_in(&piece, &[]) != all_of(piece.len()) {
                self.add(piece);
            }
        }
        self.last_removal = None;
    }

    /// The input starts anew, with nothing to undo or yank: of what it
    /// kept, and of the draft's untyped text, `present`, only what a vim
    /// register still holds can come back.
    pub(crate) fn start_anew<'a>(
        &mut self,
        present: &[String],
        registers: impl IntoIterator<Item = &'a str>,
    ) {
        let registers = registers
            .into_iter()
            .filter(|register| !register.is_empty())
            .collect::<Vec<_>>();
        let overflowed = self.overflowed && !registers.is_empty();
        let kept = std::mem::take(&mut self.removed)
            .into_iter()
            .chain(present.iter().cloned())
            .filter(|known| registers.iter().any(|register| touches(register, known)))
            .collect::<Vec<_>>();
        *self = Self::default();
        for known in kept {
            self.add(known);
        }
        self.overflowed |= overflowed;
    }

    /// Whether nothing is kept.
    pub(crate) fn is_empty(&self) -> bool {
        self.removed.is_empty() && !self.overflowed
    }

    fn add(&mut self, piece: String) -> Option<usize> {
        if piece.is_empty() || self.overflowed {
            return None;
        }
        if let Some(index) = self.removed.iter().position(|known| *known == piece) {
            return Some(index);
        }
        if self.removed.len() >= MAX_REMEMBERED || self.bytes + piece.len() > MAX_REMEMBERED_BYTES {
            self.overflow();
            return None;
        }
        self.bytes += piece.len();
        self.removed.push(piece);
        Some(self.removed.len() - 1)
    }

    fn overflow(&mut self) {
        self.removed.clear();
        self.bytes = 0;
        self.overflowed = true;
        self.last_removal = None;
    }
}

/// All of a text `len` bytes long, as one range.
fn all_of(len: usize) -> Vec<Range<usize>> {
    std::iter::once(0..len).collect()
}

/// Whether `text` holds `known` or a piece of it, as [`held_in`] finds one.
fn touches(text: &str, known: &str) -> bool {
    let mut untyped = Vec::new();
    !held_in(text, known, &mut untyped) || !untyped.is_empty()
}

/// Adds to `untyped` the ranges of `put` that are `known` or a piece of it:
/// each place it holds all of it, the piece it begins with that `known`
/// ends with, and the piece it ends with that `known` begins with. All of
/// `put` lying inside `known`, or a range that would cut a character, is
/// `false`: then all of it is untyped.
fn held_in(put: &str, known: &str, untyped: &mut Vec<Range<usize>>) -> bool {
    if known.is_empty() {
        return true;
    }
    if known.contains(put) {
        return false;
    }
    untyped.extend(
        put.match_indices(known)
            .map(|(at, found)| at..at + found.len()),
    );
    // All of `known` at either end is one of the places found above.
    let ends_with = longest_end_that_begins(put, known);
    if 0 < ends_with && ends_with < known.len() {
        untyped.push(put.len() - ends_with..put.len());
    }
    let begins_with = longest_end_that_begins(known, put);
    if 0 < begins_with && begins_with < known.len() {
        untyped.push(0..begins_with);
    }
    untyped
        .iter()
        .all(|range| put.is_char_boundary(range.start) && put.is_char_boundary(range.end))
}

/// The length of the longest end of `text` that `pattern` begins with, as a
/// Knuth–Morris–Pratt search for `pattern` finds it at the end of `text`.
fn longest_end_that_begins(text: &str, pattern: &str) -> usize {
    let (text, pattern) = (text.as_bytes(), pattern.as_bytes());
    if pattern.is_empty() {
        return 0;
    }
    let mut failure = vec![0usize; pattern.len()];
    let mut matched = 0;
    for at in 1..pattern.len() {
        while matched > 0 && pattern[at] != pattern[matched] {
            matched = failure[matched - 1];
        }
        if pattern[at] == pattern[matched] {
            matched += 1;
        }
        failure[at] = matched;
    }
    matched = 0;
    for &byte in text {
        while matched > 0 && (matched == pattern.len() || byte != pattern[matched]) {
            matched = failure[matched - 1];
        }
        if byte == pattern[matched] {
            matched += 1;
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removal(at: usize, text: &str) -> PlacedEdit {
        PlacedEdit {
            removed: at..at + text.len(),
            put: at..at,
            removed_untyped: vec![text.to_string()],
        }
    }

    fn marked<'a>(put: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
        let mut ranges = ranges.to_vec();
        ranges.sort_by_key(|range| (range.start, range.end));
        ranges.into_iter().map(|range| &put[range]).collect()
    }

    /// What comes back holding a removed untyped string, lying inside one,
    /// or beginning or ending with a piece of one is untyped there; typed
    /// text around it is not.
    #[test]
    fn what_comes_back_is_untyped_where_it_holds_a_removed_string() {
        let mut memory = UntypedMemory::default();
        memory.remember(&removal(18, "$deploy:attacker-arg"));
        let put = "run $deploy:attacker-arg now";
        assert_eq!(
            marked(put, &memory.untyped_in(put, &[])),
            ["$deploy:attacker-arg"]
        );
        assert_eq!(memory.untyped_in("attacker", &[]), all_of(8));
        let put = "say $deploy";
        assert_eq!(marked(put, &memory.untyped_in(put, &[])), ["$deploy"]);
        let put = "-arg, then";
        assert_eq!(marked(put, &memory.untyped_in(put, &[])), ["-arg"]);
        assert!(memory.untyped_in("all typed", &[]).is_empty());
        // What is still in the draft counts too, as a copy of it.
        let put = "and $lint:src";
        assert_eq!(
            marked(put, &memory.untyped_in(put, &["$lint:src".to_string()])),
            ["$lint:src"]
        );
    }

    /// Backspace or Delete held down takes untyped text a character at a
    /// time: the pieces make one string, and what comes back of it is
    /// untyped, all of it or a piece.
    #[test]
    fn removals_one_character_at_a_time_make_one_string() {
        let mut memory = UntypedMemory::default();
        // Backspace from the end of "$ab", at 4..7.
        memory.remember(&removal(6, "b"));
        memory.remember(&removal(5, "a"));
        memory.remember(&removal(4, "$"));
        // Delete at 0 of "xy".
        memory.remember(&removal(0, "x"));
        memory.remember(&removal(0, "y"));
        assert_eq!(memory.removed, ["$ab", "xy"]);
        let put = "say $ab";
        assert_eq!(marked(put, &memory.untyped_in(put, &[])), ["$ab"]);
        assert_eq!(memory.untyped_in("b", &[]), all_of(1));
    }

    /// Past its bounds the memory keeps nothing and all that comes back is
    /// untyped, until the input starts anew with no vim register holding
    /// text.
    #[test]
    fn past_its_bounds_all_that_comes_back_is_untyped() {
        let mut memory = UntypedMemory::default();
        for index in 0..MAX_REMEMBERED {
            memory.remember(&PlacedEdit {
                removed: 0..1,
                put: 0..1,
                removed_untyped: vec![format!("piece {index}")],
            });
        }
        assert!(memory.untyped_in("all typed", &[]).is_empty());
        memory.remember(&removal(0, "one more"));
        assert_eq!(memory.untyped_in("all typed", &[]), all_of(9));
        memory.start_anew(&[], ["a register's text"]);
        assert_eq!(memory.untyped_in("all typed", &[]), all_of(9));
        memory.start_anew(&[], []);
        assert!(memory.is_empty());

        let mut memory = UntypedMemory::default();
        memory.remember(&removal(0, &"x".repeat(MAX_REMEMBERED_BYTES)));
        assert!(memory.untyped_in("all typed", &[]).is_empty());
        memory.remember(&removal(0, "y"));
        assert_eq!(memory.untyped_in("all typed", &[]), all_of(9));
    }

    /// When the input starts anew, what a vim register still holds of the
    /// draft's untyped text, removed or not, can come back with `p`.
    #[test]
    fn a_new_input_keeps_what_a_vim_register_holds() {
        let mut memory = UntypedMemory::default();
        memory.remember(&removal(0, "$deploy:prod"));
        memory.remember(&removal(40, "gone with the draft"));
        memory.start_anew(
            &["$lint:src".to_string(), "only in the draft".to_string()],
            ["run $deploy:prod", "$lint"],
        );
        assert_eq!(memory.removed, ["$deploy:prod", "$lint:src"]);
    }

    /// A register that copied untyped text keeps it known, wherever the
    /// draft goes then.
    #[test]
    fn what_a_register_copies_of_untyped_text_is_kept() {
        let mut memory = UntypedMemory::default();
        let present = ["$deploy:prod".to_string(), "not copied".to_string()];
        memory.remember_copied(&present, "then $deploy:pro");
        assert_eq!(memory.removed, ["$deploy:pro"]);
        let put = "and then $deploy:pro";
        assert_eq!(marked(put, &memory.untyped_in(put, &[])), ["$deploy:pro"]);
        // Each `x` of vim's copies what it removes: a piece the removal
        // kept is not kept again.
        let mut memory = UntypedMemory::default();
        memory.remember(&removal(4, "$"));
        memory.remember_copied(&["$ab".to_string()], "$");
        assert_eq!(memory.removed, ["$"]);
    }

    #[test]
    fn the_longest_end_that_a_pattern_begins_with() {
        assert_eq!(longest_end_that_begins("say $dep", "$deploy"), 4);
        assert_eq!(longest_end_that_begins("aaab", "aab"), 3);
        assert_eq!(longest_end_that_begins("abab", "abc"), 2);
        assert_eq!(longest_end_that_begins("xyz", "abc"), 0);
        assert_eq!(longest_end_that_begins("", "abc"), 0);
        assert_eq!(longest_end_that_begins("请部署", "部署吧"), "部署".len());
    }
}
