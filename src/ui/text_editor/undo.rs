use std::collections::VecDeque;

use zeroize::Zeroizing;

use crate::state::note_text::{NoteText, Position, TextEditOp};

const MAX_UNDO_STEPS: usize = 200;
const MAX_UNDO_BYTES: usize = 8 * 1024 * 1024;
const COALESCE_WINDOW_SECS: f64 = 0.6;
const MAX_COALESCED_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Backspace,
    Other,
}

struct UndoEntry {
    op: TextEditOp,
    kind: EditKind,
    cursor_before: Position,
    anchor_before: Option<Position>,
    cursor_after: Position,
    time: f64,
}

impl UndoEntry {
    fn byte_size(&self) -> usize {
        self.op.old_text.len() + self.op.new_text.len()
    }
}

#[derive(Default)]
pub struct UndoStack {
    undo: VecDeque<UndoEntry>,
    redo: Vec<UndoEntry>,
    undo_bytes: usize,
}

impl UndoStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(
        &mut self,
        op: TextEditOp,
        kind: EditKind,
        cursor_before: Position,
        anchor_before: Option<Position>,
        cursor_after: Position,
        time: f64,
    ) {
        if op.range.is_empty() && op.new_text.is_empty() {
            return;
        }
        self.redo.clear();

        let mut coalesced = false;
        if anchor_before.is_none() && kind != EditKind::Other {
            if let Some(last) = self.undo.back_mut() {
                let before_bytes = last.byte_size();
                if try_coalesce(last, &op, kind, cursor_after, time) {
                    self.undo_bytes = self.undo_bytes - before_bytes + last.byte_size();
                    coalesced = true;
                }
            }
        }

        if !coalesced {
            let entry = UndoEntry {
                op,
                kind,
                cursor_before,
                anchor_before,
                cursor_after,
                time,
            };
            self.undo_bytes += entry.byte_size();
            self.undo.push_back(entry);
        }

        while self.undo.len() > MAX_UNDO_STEPS
            || (self.undo.len() > 1 && self.undo_bytes > MAX_UNDO_BYTES)
        {
            if let Some(evicted) = self.undo.pop_front() {
                self.undo_bytes = self.undo_bytes.saturating_sub(evicted.byte_size());
            }
        }
    }

    pub fn undo(&mut self, doc: &mut NoteText) -> Option<(Position, Option<Position>)> {
        let entry = self.undo.pop_back()?;
        self.undo_bytes = self.undo_bytes.saturating_sub(entry.byte_size());
        doc.undo_op(&entry.op);
        let restored = (entry.cursor_before, entry.anchor_before);
        self.redo.push(entry);
        Some(restored)
    }

    pub fn redo(&mut self, doc: &mut NoteText) -> Option<(Position, Option<Position>)> {
        let entry = self.redo.pop()?;
        doc.redo_op(&entry.op);
        let cursor = entry.cursor_after;
        self.undo_bytes += entry.byte_size();
        self.undo.push_back(entry);
        Some((cursor, None))
    }

    #[cfg(test)]
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }
}

fn try_coalesce(
    last: &mut UndoEntry,
    op: &TextEditOp,
    kind: EditKind,
    cursor_after: Position,
    time: f64,
) -> bool {
    if last.kind != kind || last.anchor_before.is_some() {
        return false;
    }
    if (time - last.time).abs() > COALESCE_WINDOW_SECS {
        return false;
    }

    match kind {
        EditKind::Typing => {
            if last.op.old_text.is_empty()
                && op.old_text.is_empty()
                && op.range.start == last.op.new_end
                && !last.op.new_text.contains('\n')
                && !op.new_text.contains('\n')
                && op.new_text.chars().count() == 1
                && last.op.new_text.len() + op.new_text.len() <= MAX_COALESCED_BYTES
            {
                let mut combined = Zeroizing::new(String::with_capacity(
                    last.op.new_text.len() + op.new_text.len(),
                ));
                combined.push_str(&last.op.new_text);
                combined.push_str(&op.new_text);
                last.op.new_text = combined;
                last.op.new_end = op.new_end;
                last.cursor_after = cursor_after;
                last.time = time;
                return true;
            }
        }
        EditKind::Backspace => {
            if last.op.new_text.is_empty()
                && op.new_text.is_empty()
                && op.range.end == last.op.range.start
                && !last.op.old_text.contains('\n')
                && !op.old_text.contains('\n')
                && op.old_text.chars().count() == 1
                && last.op.old_text.len() + op.old_text.len() <= MAX_COALESCED_BYTES
            {
                let mut combined = Zeroizing::new(String::with_capacity(
                    op.old_text.len() + last.op.old_text.len(),
                ));
                combined.push_str(&op.old_text);
                combined.push_str(&last.op.old_text);
                last.op.old_text = combined;
                last.op.range.start = op.range.start;
                last.op.new_end = op.range.start;
                last.cursor_after = cursor_after;
                last.time = time;
                return true;
            }
        }
        EditKind::Other => {}
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::note_text::TextRange;

    #[test]
    fn coalesces_typing_and_supports_undo_redo() {
        let mut doc = NoteText::new();
        let mut stack = UndoStack::new();

        let op1 = doc.insert_str(Position::new(0, 0), "h");
        stack.record(op1, EditKind::Typing, Position::new(0, 0), None, Position::new(0, 1), 1.0);
        let op2 = doc.insert_str(Position::new(0, 1), "i");
        stack.record(op2, EditKind::Typing, Position::new(0, 1), None, Position::new(0, 2), 1.1);
        assert_eq!(stack.undo_len(), 1);
        assert_eq!(doc.to_string_lossy(), "hi");

        // After pause, starts a new undo group.
        let op3 = doc.insert_str(Position::new(0, 2), "!");
        stack.record(op3, EditKind::Typing, Position::new(0, 2), None, Position::new(0, 3), 2.5);
        assert_eq!(stack.undo_len(), 2);
        assert_eq!(doc.to_string_lossy(), "hi!");

        let (cur, _) = stack.undo(&mut doc).unwrap();
        assert_eq!(doc.to_string_lossy(), "hi");
        assert_eq!(cur, Position::new(0, 2));

        let (cur, _) = stack.undo(&mut doc).unwrap();
        assert_eq!(doc.to_string_lossy(), "");
        assert_eq!(cur, Position::new(0, 0));

        let (cur, _) = stack.redo(&mut doc).unwrap();
        assert_eq!(doc.to_string_lossy(), "hi");
        assert_eq!(cur, Position::new(0, 2));

        let (cur, _) = stack.redo(&mut doc).unwrap();
        assert_eq!(doc.to_string_lossy(), "hi!");
        assert_eq!(cur, Position::new(0, 3));
    }

    #[test]
    fn coalesces_backspaces_only_with_backspaces() {
        let mut doc = NoteText::from_str("hello");
        let mut stack = UndoStack::new();

        let op1 = doc.delete_range(TextRange::new(Position::new(0, 4), Position::new(0, 5)));
        stack.record(op1, EditKind::Backspace, Position::new(0, 5), None, Position::new(0, 4), 1.0);
        let op2 = doc.delete_range(TextRange::new(Position::new(0, 3), Position::new(0, 4)));
        stack.record(op2, EditKind::Backspace, Position::new(0, 4), None, Position::new(0, 3), 1.1);
        assert_eq!(stack.undo_len(), 1);
        assert_eq!(doc.to_string_lossy(), "hel");

        let (cur, _) = stack.undo(&mut doc).unwrap();
        assert_eq!(doc.to_string_lossy(), "hello");
        assert_eq!(cur, Position::new(0, 5));
    }

    #[test]
    fn does_not_coalesce_paste_cut_or_delete_with_typing_or_backspace() {
        let mut doc = NoteText::from_str("abcd");
        let mut stack = UndoStack::new();

        // Paste ("XY") followed immediately by Typing ("z") must be two separate steps.
        let paste = doc.insert_str(Position::new(0, 4), "XY");
        stack.record(paste, EditKind::Other, Position::new(0, 4), None, Position::new(0, 6), 1.0);
        let typed = doc.insert_str(Position::new(0, 6), "z");
        stack.record(typed, EditKind::Typing, Position::new(0, 6), None, Position::new(0, 7), 1.05);
        assert_eq!(stack.undo_len(), 2);

        // Delete forward at col 3 followed immediately by Backspace at col 3 must not coalesce.
        let del = doc.delete_range(TextRange::new(Position::new(0, 3), Position::new(0, 4)));
        stack.record(del, EditKind::Other, Position::new(0, 3), None, Position::new(0, 3), 1.1);
        let bs = doc.delete_range(TextRange::new(Position::new(0, 2), Position::new(0, 3)));
        stack.record(bs, EditKind::Backspace, Position::new(0, 3), None, Position::new(0, 2), 1.15);
        assert_eq!(stack.undo_len(), 4);
    }

    #[test]
    fn respects_step_limit_and_byte_budget() {
        let mut doc = NoteText::new();
        let mut stack = UndoStack::new();

        for i in 0..250 {
            let pos = doc.end_position();
            let op = doc.insert_str(pos, "a");
            let after = op.new_end;
            stack.record(op, EditKind::Other, pos, None, after, i as f64);
        }
        assert_eq!(stack.undo_len(), MAX_UNDO_STEPS);
    }
}
