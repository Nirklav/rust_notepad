use zeroize::Zeroizing;

use crate::state::note_text::{NoteText, Position, TextRange};

use super::layout::LineLayoutCache;
use super::undo::{EditKind, UndoStack};

pub struct EditorState {
    pub cursor: Position,
    pub prefer_next_row: bool,
    pub anchor: Option<Position>,
    pub preferred_x: Option<f32>,
    pub undo: UndoStack,
    pub layout_cache: LineLayoutCache,
    pub last_interaction_time: f64,
    pub scroll_to_cursor: u8,
    pub reset_scroll: bool,
    pub ime_preedit: Option<Zeroizing<String>>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new()
    }
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            cursor: Position::default(),
            prefer_next_row: true,
            anchor: None,
            preferred_x: None,
            undo: UndoStack::new(),
            layout_cache: LineLayoutCache::new(),
            last_interaction_time: 0.0,
            scroll_to_cursor: 0,
            reset_scroll: true,
            ime_preedit: None,
        }
    }

    pub fn request_scroll_to_cursor(&mut self) {
        self.scroll_to_cursor = 3;
    }

    pub fn clamp(&mut self, doc: &NoteText) {
        self.cursor = doc.clamp_position(self.cursor);
        if let Some(anchor) = self.anchor {
            let clamped = doc.clamp_position(anchor);
            if clamped == self.cursor {
                self.anchor = None;
            } else {
                self.anchor = Some(clamped);
            }
        }
    }

    pub fn selection(&self) -> Option<TextRange> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else {
            Some(TextRange::new(anchor, self.cursor))
        }
    }

    pub fn selected_text(&self, doc: &NoteText) -> Option<Zeroizing<String>> {
        self.selection().map(|range| doc.slice(range))
    }

    pub fn select_all(&mut self, doc: &NoteText) {
        let end = doc.end_position();
        if end == Position::default() {
            self.anchor = None;
            self.cursor = Position::default();
        } else {
            self.anchor = Some(Position::default());
            self.cursor = end;
        }
        self.prefer_next_row = false;
        self.preferred_x = None;
    }

    pub fn move_to(&mut self, pos: Position, prefer_next_row: bool, select: bool) {
        if select {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
            self.cursor = pos;
            if self.anchor == Some(self.cursor) {
                self.anchor = None;
            }
        } else {
            self.anchor = None;
            self.cursor = pos;
        }
        self.prefer_next_row = prefer_next_row;
    }

    pub fn move_left(&mut self, doc: &NoteText, select: bool, by_word: bool) {
        self.preferred_x = None;
        if !select {
            if let Some(range) = self.selection() {
                self.anchor = None;
                self.cursor = range.start;
                self.prefer_next_row = true;
                return;
            }
        }
        let target = if by_word {
            prev_word_pos(doc, self.cursor)
        } else {
            prev_char_pos(doc, self.cursor)
        };
        self.move_to(target, true, select);
    }

    pub fn move_right(&mut self, doc: &NoteText, select: bool, by_word: bool) {
        self.preferred_x = None;
        if !select {
            if let Some(range) = self.selection() {
                self.anchor = None;
                self.cursor = range.end;
                self.prefer_next_row = true;
                return;
            }
        }
        let target = if by_word {
            next_word_pos(doc, self.cursor)
        } else {
            next_char_pos(doc, self.cursor)
        };
        self.move_to(target, true, select);
    }

    pub fn move_line_start(&mut self, select: bool) {
        self.preferred_x = None;
        self.move_to(Position::new(self.cursor.line, 0), false, select);
    }

    pub fn move_line_end(&mut self, doc: &NoteText, select: bool) {
        self.preferred_x = None;
        let col = doc.line_char_len(self.cursor.line);
        self.move_to(Position::new(self.cursor.line, col), false, select);
    }

    pub fn move_doc_start(&mut self, select: bool) {
        self.preferred_x = None;
        self.move_to(Position::default(), false, select);
    }

    pub fn move_doc_end(&mut self, doc: &NoteText, select: bool) {
        self.preferred_x = None;
        self.move_to(doc.end_position(), false, select);
    }

    pub fn select_word_at(&mut self, doc: &NoteText, pos: Position) {
        let pos = doc.clamp_position(pos);
        let line = doc.line_str(pos.line);
        let len = doc.line_char_len(pos.line);
        if len == 0 {
            self.anchor = None;
            self.cursor = pos;
            self.prefer_next_row = false;
            return;
        }
        let idx = pos.col.min(len - 1);
        let Some((byte_idx, target_ch)) = line.char_indices().nth(idx) else {
            return;
        };
        let class = char_class(target_ch);

        let mut start = idx;
        for ch in line[..byte_idx].chars().rev() {
            if char_class(ch) == class {
                start -= 1;
            } else {
                break;
            }
        }
        let mut end = idx + 1;
        for ch in line[byte_idx + target_ch.len_utf8()..].chars() {
            if char_class(ch) == class {
                end += 1;
            } else {
                break;
            }
        }
        self.anchor = Some(Position::new(pos.line, start));
        self.cursor = Position::new(pos.line, end);
        self.prefer_next_row = false;
        self.preferred_x = None;
    }

    pub fn select_line(&mut self, doc: &NoteText, line: usize) {
        let line = line.min(doc.line_count() - 1);
        let start = Position::new(line, 0);
        let end = if line + 1 < doc.line_count() {
            Position::new(line + 1, 0)
        } else {
            Position::new(line, doc.line_char_len(line))
        };
        if start == end {
            self.anchor = None;
            self.cursor = start;
        } else {
            self.anchor = Some(start);
            self.cursor = end;
        }
        self.prefer_next_row = false;
        self.preferred_x = None;
    }

    pub fn insert_text(&mut self, doc: &mut NoteText, text: &str, kind: EditKind, time: f64) -> bool {
        let range = self
            .selection()
            .unwrap_or_else(|| TextRange::new(self.cursor, self.cursor));
        if range.is_empty() && text.is_empty() {
            return false;
        }
        let effective_kind = if range.is_empty() {
            kind
        } else {
            EditKind::Other
        };
        let cursor_before = self.cursor;
        let anchor_before = self.anchor;
        let op = doc.replace_range(range, text);
        let new_cursor = op.new_end;
        self.undo.record(
            op,
            effective_kind,
            cursor_before,
            anchor_before,
            new_cursor,
            time,
        );
        self.cursor = new_cursor;
        self.prefer_next_row = true;
        self.anchor = None;
        self.preferred_x = None;
        self.request_scroll_to_cursor();
        self.last_interaction_time = time;
        true
    }

    pub fn delete_selection(&mut self, doc: &mut NoteText, time: f64) -> bool {
        let Some(range) = self.selection() else {
            return false;
        };
        let cursor_before = self.cursor;
        let anchor_before = self.anchor;
        let op = doc.delete_range(range);
        let new_cursor = op.new_end;
        self.undo.record(
            op,
            EditKind::Other,
            cursor_before,
            anchor_before,
            new_cursor,
            time,
        );
        self.cursor = new_cursor;
        self.prefer_next_row = true;
        self.anchor = None;
        self.preferred_x = None;
        self.request_scroll_to_cursor();
        self.last_interaction_time = time;
        true
    }

    pub fn backspace(&mut self, doc: &mut NoteText, by_word: bool, time: f64) -> bool {
        if self.delete_selection(doc, time) {
            return true;
        }
        let start = if by_word {
            prev_word_pos(doc, self.cursor)
        } else {
            prev_char_pos(doc, self.cursor)
        };
        if start == self.cursor {
            return false;
        }
        let kind = if by_word {
            EditKind::Other
        } else {
            EditKind::Backspace
        };
        let cursor_before = self.cursor;
        let op = doc.delete_range(TextRange::new(start, self.cursor));
        let new_cursor = op.new_end;
        self.undo
            .record(op, kind, cursor_before, None, new_cursor, time);
        self.cursor = new_cursor;
        self.prefer_next_row = true;
        self.anchor = None;
        self.preferred_x = None;
        self.request_scroll_to_cursor();
        self.last_interaction_time = time;
        true
    }

    pub fn delete_forward(&mut self, doc: &mut NoteText, by_word: bool, time: f64) -> bool {
        if self.delete_selection(doc, time) {
            return true;
        }
        let end = if by_word {
            next_word_pos(doc, self.cursor)
        } else {
            next_char_pos(doc, self.cursor)
        };
        if end == self.cursor {
            return false;
        }
        let cursor_before = self.cursor;
        let op = doc.delete_range(TextRange::new(self.cursor, end));
        let new_cursor = op.new_end;
        self.undo
            .record(op, EditKind::Other, cursor_before, None, new_cursor, time);
        self.cursor = new_cursor;
        self.prefer_next_row = true;
        self.anchor = None;
        self.preferred_x = None;
        self.request_scroll_to_cursor();
        self.last_interaction_time = time;
        true
    }

    pub fn decrease_indentation(&mut self, doc: &mut NoteText, time: f64) -> bool {
        let line_idx = self.cursor.line;
        let line = doc.line_str(line_idx);
        let remove_chars = if line.starts_with('\t') {
            1
        } else {
            line.chars().take(4).take_while(|&c| c == ' ').count()
        };
        if remove_chars == 0 {
            return false;
        }
        let cursor_before = self.cursor;
        let anchor_before = self.anchor;
        let op = doc.delete_range(TextRange::new(
            Position::new(line_idx, 0),
            Position::new(line_idx, remove_chars),
        ));
        let new_cursor = Position::new(line_idx, self.cursor.col.saturating_sub(remove_chars));
        self.undo.record(
            op,
            EditKind::Other,
            cursor_before,
            anchor_before,
            new_cursor,
            time,
        );
        self.cursor = new_cursor;
        self.prefer_next_row = true;
        self.anchor = None;
        self.preferred_x = None;
        self.request_scroll_to_cursor();
        self.last_interaction_time = time;
        true
    }

    pub fn undo(&mut self, doc: &mut NoteText, time: f64) -> bool {
        let Some((cursor, anchor)) = self.undo.undo(doc) else {
            return false;
        };
        self.cursor = doc.clamp_position(cursor);
        self.prefer_next_row = true;
        self.anchor = anchor.map(|a| doc.clamp_position(a));
        self.preferred_x = None;
        self.request_scroll_to_cursor();
        self.last_interaction_time = time;
        true
    }

    pub fn redo(&mut self, doc: &mut NoteText, time: f64) -> bool {
        let Some((cursor, anchor)) = self.undo.redo(doc) else {
            return false;
        };
        self.cursor = doc.clamp_position(cursor);
        self.prefer_next_row = true;
        self.anchor = anchor.map(|a| doc.clamp_position(a));
        self.preferred_x = None;
        self.request_scroll_to_cursor();
        self.last_interaction_time = time;
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    Word,
    Punctuation,
}

fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punctuation
    }
}

fn prev_char_pos(doc: &NoteText, pos: Position) -> Position {
    if pos.col > 0 {
        Position::new(pos.line, pos.col - 1)
    } else if pos.line > 0 {
        let prev_line = pos.line - 1;
        Position::new(prev_line, doc.line_char_len(prev_line))
    } else {
        pos
    }
}

fn next_char_pos(doc: &NoteText, pos: Position) -> Position {
    let line_len = doc.line_char_len(pos.line);
    if pos.col < line_len {
        Position::new(pos.line, pos.col + 1)
    } else if pos.line + 1 < doc.line_count() {
        Position::new(pos.line + 1, 0)
    } else {
        pos
    }
}

fn prev_word_pos(doc: &NoteText, pos: Position) -> Position {
    if pos.col == 0 {
        if pos.line > 0 {
            let prev_line = pos.line - 1;
            return Position::new(prev_line, doc.line_char_len(prev_line));
        }
        return pos;
    }
    let line = doc.line_str(pos.line);
    let col = pos.col.min(doc.line_char_len(pos.line));
    let byte_end = line
        .char_indices()
        .nth(col)
        .map_or(line.len(), |(idx, _)| idx);
    let prefix = &line[..byte_end];

    let mut rev = prefix.chars().rev().peekable();
    let mut i = col;
    while rev.peek().is_some_and(|&c| char_class(c) == CharClass::Whitespace) {
        rev.next();
        i -= 1;
    }
    if let Some(&first) = rev.peek() {
        let class = char_class(first);
        while rev.peek().is_some_and(|&c| char_class(c) == class) {
            rev.next();
            i -= 1;
        }
    }
    Position::new(pos.line, i)
}

fn next_word_pos(doc: &NoteText, pos: Position) -> Position {
    let line_len = doc.line_char_len(pos.line);
    if pos.col >= line_len {
        if pos.line + 1 < doc.line_count() {
            return Position::new(pos.line + 1, 0);
        }
        return pos;
    }
    let line = doc.line_str(pos.line);
    let mut iter = line.chars().skip(pos.col).peekable();
    let mut i = pos.col;
    if let Some(&first) = iter.peek() {
        let class = char_class(first);
        if class != CharClass::Whitespace {
            while iter.peek().is_some_and(|&c| char_class(c) == class) {
                iter.next();
                i += 1;
            }
        }
    }
    while iter.peek().is_some_and(|&c| char_class(c) == CharClass::Whitespace) {
        iter.next();
        i += 1;
    }
    Position::new(pos.line, i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_navigation_and_selection_work_with_unicode() {
        let mut doc = NoteText::from_str("привет, мир!\nвторая строка");
        let mut state = EditorState::new();

        state.move_right(&doc, false, true);
        assert_eq!(state.cursor, Position::new(0, 6)); // after "привет"
        state.move_right(&doc, false, true);
        assert_eq!(state.cursor, Position::new(0, 8)); // after ", "
        state.move_right(&doc, true, true);
        assert_eq!(state.selected_text(&doc).as_deref().map(String::as_str), Some("мир"));

        state.insert_text(&mut doc, "Rust", EditKind::Other, 1.0);
        assert_eq!(doc.to_string_lossy(), "привет, Rust!\nвторая строка");

        state.undo(&mut doc, 2.0);
        assert_eq!(doc.to_string_lossy(), "привет, мир!\nвторая строка");
    }

    #[test]
    fn backspace_and_delete_join_lines() {
        let mut doc = NoteText::from_str("abc\ndef");
        let mut state = EditorState::new();
        state.cursor = Position::new(1, 0);

        state.backspace(&mut doc, false, 1.0);
        assert_eq!(doc.to_string_lossy(), "abcdef");
        assert_eq!(state.cursor, Position::new(0, 3));

        state.delete_forward(&mut doc, false, 2.0);
        assert_eq!(doc.to_string_lossy(), "abcef");

        state.undo(&mut doc, 3.0);
        assert_eq!(doc.to_string_lossy(), "abcdef");
        state.undo(&mut doc, 4.0);
        assert_eq!(doc.to_string_lossy(), "abc\ndef");
        assert_eq!(state.cursor, Position::new(1, 0));
    }

    #[test]
    fn select_word_and_line_edge_cases() {
        let doc = NoteText::from_str("foo bar\n\nпоследняя");
        let mut state = EditorState::new();

        state.select_word_at(&doc, Position::new(0, 1));
        assert_eq!(state.selected_text(&doc).as_deref().map(String::as_str), Some("foo"));

        state.select_word_at(&doc, Position::new(1, 0));
        assert!(state.selection().is_none());

        state.select_line(&doc, 0);
        assert_eq!(state.selected_text(&doc).as_deref().map(String::as_str), Some("foo bar\n"));

        state.select_line(&doc, 2);
        assert_eq!(state.selected_text(&doc).as_deref().map(String::as_str), Some("последняя"));
    }
}
