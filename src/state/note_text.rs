use std::fmt;
use std::io::{self, Write};
use std::ops::Range;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::error::AppError;
use crate::hash::Fingerprint;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }

    pub fn as_bytes(self) -> &'static [u8] {
        self.as_str().as_bytes()
    }

    pub fn byte_len(self) -> usize {
        self.as_str().len()
    }

    pub fn char_len(self) -> usize {
        self.as_str().len()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: usize,
    pub col: usize,
}

impl Position {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextRange {
    pub start: Position,
    pub end: Position,
}

impl TextRange {
    pub fn new(a: Position, b: Position) -> Self {
        if a <= b {
            Self { start: a, end: b }
        } else {
            Self { start: b, end: a }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

#[derive(Clone)]
pub struct TextEditOp {
    pub range: TextRange,
    pub old_text: Zeroizing<String>,
    pub new_end: Position,
    pub new_text: Zeroizing<String>,
}

impl fmt::Debug for TextEditOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextEditOp")
            .field("range", &self.range)
            .field("new_end", &self.new_end)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct LineText(String);

impl Drop for LineText {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone)]
struct NoteLine {
    text: Arc<LineText>,
    char_len: usize,
    rev: u64,
}

impl NoteLine {
    fn new(text: String, rev: u64) -> Self {
        let char_len = text.chars().count();
        Self {
            text: Arc::new(LineText(text)),
            char_len,
            rev,
        }
    }

    fn empty(rev: u64) -> Self {
        Self {
            text: Arc::new(LineText(String::new())),
            char_len: 0,
            rev,
        }
    }

    fn as_str(&self) -> &str {
        &self.text.0
    }

    /// Replaces a byte range by allocating an exact-sized `LineText` so the old
    /// buffer is dropped and zeroized rather than reallocated or left in spare capacity.
    fn replace_bytes(&mut self, range: Range<usize>, replacement: &str, next_rev: u64) {
        let old = self.as_str();
        let new_len = old.len() - (range.end - range.start) + replacement.len();
        let mut updated = String::with_capacity(new_len);
        updated.push_str(&old[..range.start]);
        updated.push_str(replacement);
        updated.push_str(&old[range.end..]);
        self.text = Arc::new(LineText(updated));
        self.rev = next_rev;
    }

    fn byte_index(&self, col: usize) -> usize {
        if col >= self.char_len {
            return self.text.0.len();
        }
        self.text
            .0
            .char_indices()
            .nth(col)
            .map_or(self.text.0.len(), |(idx, _)| idx)
    }
}

#[derive(Clone)]
pub struct NoteText {
    lines: Vec<NoteLine>,
    line_ending: LineEnding,
    char_count: usize,
    byte_len: usize,
    doc_rev: u64,
    next_line_rev: u64,
}

impl Default for NoteText {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for NoteText {
    fn eq(&self, other: &Self) -> bool {
        let endings_match = self.lines.len() <= 1 || self.line_ending == other.line_ending;
        endings_match
            && self.byte_len == other.byte_len
            && self.lines.len() == other.lines.len()
            && self
                .lines
                .iter()
                .zip(other.lines.iter())
                .all(|(a, b)| Arc::ptr_eq(&a.text, &b.text) || a.text.0 == b.text.0)
    }
}

impl Eq for NoteText {}

impl fmt::Debug for NoteText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NoteText")
            .field("lines", &self.lines.len())
            .field("char_count", &self.char_count)
            .field("byte_len", &self.byte_len)
            .finish()
    }
}

impl From<&str> for NoteText {
    fn from(s: &str) -> Self {
        Self::from_str(s)
    }
}

impl From<String> for NoteText {
    fn from(mut s: String) -> Self {
        let note = Self::from_str(&s);
        s.zeroize();
        note
    }
}

impl NoteText {
    pub fn new() -> Self {
        Self {
            lines: vec![NoteLine::empty(1)],
            line_ending: LineEnding::Lf,
            char_count: 0,
            byte_len: 0,
            doc_rev: 0,
            next_line_rev: 2,
        }
    }

    pub fn from_str(s: &str) -> Self {
        let line_ending = detect_line_ending(s);
        let mut lines = Vec::new();
        let mut next_line_rev = 1u64;
        let mut content_chars = 0usize;
        let mut content_bytes = 0usize;

        let raw_lines: Box<dyn Iterator<Item = &str>> = match line_ending {
            LineEnding::CrLf => Box::new(s.split("\r\n")),
            LineEnding::Lf => Box::new(s.split('\n')),
        };
        for line in raw_lines {
            let note_line = NoteLine::new(line.to_owned(), next_line_rev);
            next_line_rev += 1;
            content_chars += note_line.char_len;
            content_bytes += note_line.as_str().len();
            lines.push(note_line);
        }

        if lines.is_empty() {
            lines.push(NoteLine::empty(next_line_rev));
            next_line_rev += 1;
        }

        let sep_count = lines.len() - 1;
        let char_count = content_chars + sep_count * line_ending.char_len();
        let byte_len = content_bytes + sep_count * line_ending.byte_len();

        Self {
            lines,
            line_ending,
            char_count,
            byte_len,
            doc_rev: 0,
            next_line_rev,
        }
    }

    pub fn from_zeroizing_string(s: Zeroizing<String>) -> Self {
        Self::from_str(&s)
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn char_count(&self) -> usize {
        self.char_count
    }

    pub fn byte_len(&self) -> usize {
        self.byte_len
    }

    pub fn doc_rev(&self) -> u64 {
        self.doc_rev
    }

    #[cfg(test)]
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].as_str().is_empty()
    }

    pub fn line_str(&self, line: usize) -> &str {
        self.lines[line].as_str()
    }

    pub fn line_char_len(&self, line: usize) -> usize {
        self.lines[line].char_len
    }

    pub fn line_rev(&self, line: usize) -> u64 {
        self.lines[line].rev
    }

    pub fn end_position(&self) -> Position {
        let last = self.lines.len() - 1;
        Position::new(last, self.lines[last].char_len)
    }

    pub fn clamp_position(&self, pos: Position) -> Position {
        let line = pos.line.min(self.lines.len() - 1);
        let col = pos.col.min(self.lines[line].char_len);
        Position::new(line, col)
    }

    pub fn slice(&self, range: TextRange) -> Zeroizing<String> {
        let start = self.clamp_position(range.start);
        let end = self.clamp_position(range.end);
        let range = TextRange::new(start, end);
        if range.is_empty() {
            return Zeroizing::new(String::new());
        }

        if range.start.line == range.end.line {
            let line = &self.lines[range.start.line];
            let start_byte = line.byte_index(range.start.col);
            let end_byte = line.byte_index(range.end.col);
            return Zeroizing::new(line.as_str()[start_byte..end_byte].to_owned());
        }

        let first = &self.lines[range.start.line];
        let first_slice = &first.as_str()[first.byte_index(range.start.col)..];
        let last = &self.lines[range.end.line];
        let last_slice = &last.as_str()[..last.byte_index(range.end.col)];

        let mut total_bytes = first_slice.len() + 1 + last_slice.len();
        for line in &self.lines[range.start.line + 1..range.end.line] {
            total_bytes += 1 + line.as_str().len();
        }

        let mut out = Zeroizing::new(String::with_capacity(total_bytes));
        out.push_str(first_slice);
        for line in &self.lines[range.start.line + 1..range.end.line] {
            out.push('\n');
            out.push_str(line.as_str());
        }
        out.push('\n');
        out.push_str(last_slice);
        out
    }

    pub fn replace_range(&mut self, range: TextRange, replacement: &str) -> TextEditOp {
        let range = TextRange::new(
            self.clamp_position(range.start),
            self.clamp_position(range.end),
        );
        let normalized = normalize_input(replacement);
        let old_text = self.slice(range);

        if range.is_empty() && normalized.is_empty() {
            return TextEditOp {
                range,
                old_text,
                new_end: range.start,
                new_text: normalized,
            };
        }

        self.delete_clamped(range);
        let new_end = self.insert_normalized(range.start, &normalized);
        self.doc_rev = self.doc_rev.wrapping_add(1);

        TextEditOp {
            range,
            old_text,
            new_end,
            new_text: normalized,
        }
    }

    #[cfg(test)]
    pub fn insert_str(&mut self, pos: Position, text: &str) -> TextEditOp {
        let pos = self.clamp_position(pos);
        self.replace_range(TextRange::new(pos, pos), text)
    }

    pub fn delete_range(&mut self, range: TextRange) -> TextEditOp {
        self.replace_range(range, "")
    }

    pub fn undo_op(&mut self, op: &TextEditOp) {
        let range = TextRange::new(op.range.start, op.new_end);
        self.delete_clamped(range);
        self.insert_normalized(op.range.start, &op.old_text);
        self.doc_rev = self.doc_rev.wrapping_add(1);
    }

    pub fn redo_op(&mut self, op: &TextEditOp) {
        self.delete_clamped(op.range);
        self.insert_normalized(op.range.start, &op.new_text);
        self.doc_rev = self.doc_rev.wrapping_add(1);
    }

    pub fn write_to(&self, writer: &mut impl Write) -> io::Result<()> {
        let sep = self.line_ending.as_bytes();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                writer.write_all(sep)?;
            }
            writer.write_all(line.as_str().as_bytes())?;
        }
        Ok(())
    }

    pub fn fingerprint(&self) -> Fingerprint {
        let mut hasher = Sha256::new();
        let sep = self.line_ending.as_bytes();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                hasher.update(sep);
            }
            hasher.update(line.as_str().as_bytes());
        }
        hasher.finalize().into()
    }

    pub fn to_zeroizing_bytes(&self, extra_capacity: usize) -> Result<Zeroizing<Vec<u8>>, AppError> {
        let capacity = self
            .byte_len
            .checked_add(extra_capacity)
            .ok_or(AppError::NoteEncryptionFailed)?;
        let mut bytes = Zeroizing::new(Vec::new());
        bytes
            .try_reserve_exact(capacity)
            .map_err(|_| AppError::NoteEncryptionFailed)?;
        let sep = self.line_ending.as_bytes();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                bytes.extend_from_slice(sep);
            }
            bytes.extend_from_slice(line.as_str().as_bytes());
        }
        Ok(bytes)
    }

    #[cfg(test)]
    pub fn to_string_lossy(&self) -> String {
        let mut buf = Vec::with_capacity(self.byte_len);
        self.write_to(&mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    fn alloc_line_rev(&mut self) -> u64 {
        let rev = self.next_line_rev;
        self.next_line_rev += 1;
        rev
    }

    fn delete_clamped(&mut self, range: TextRange) {
        if range.is_empty() {
            return;
        }

        if range.start.line == range.end.line {
            let rev = self.alloc_line_rev();
            let line = &mut self.lines[range.start.line];
            let start_byte = line.byte_index(range.start.col);
            let end_byte = line.byte_index(range.end.col);
            let removed_bytes = end_byte - start_byte;
            let removed_chars = range.end.col - range.start.col;
            line.replace_bytes(start_byte..end_byte, "", rev);
            line.char_len -= removed_chars;
            self.byte_len -= removed_bytes;
            self.char_count -= removed_chars;
            return;
        }

        let start_line_idx = range.start.line;
        let end_line_idx = range.end.line;
        let removed_seps = end_line_idx - start_line_idx;

        let prefix_byte = self.lines[start_line_idx].byte_index(range.start.col);
        let suffix_byte = self.lines[end_line_idx].byte_index(range.end.col);

        let mut removed_bytes = self.lines[start_line_idx].as_str().len() - prefix_byte;
        let mut removed_chars = self.lines[start_line_idx].char_len - range.start.col;

        for line in &self.lines[start_line_idx + 1..end_line_idx] {
            removed_bytes += line.as_str().len();
            removed_chars += line.char_len;
        }

        removed_bytes += suffix_byte;
        removed_chars += range.end.col;

        let suffix = Zeroizing::new(self.lines[end_line_idx].as_str()[suffix_byte..].to_owned());
        let suffix_chars = self.lines[end_line_idx].char_len - range.end.col;

        let rev = self.alloc_line_rev();
        let first = &mut self.lines[start_line_idx];
        let first_len = first.as_str().len();
        first.replace_bytes(prefix_byte..first_len, &suffix, rev);
        first.char_len = range.start.col + suffix_chars;

        self.lines.drain(start_line_idx + 1..=end_line_idx);

        self.byte_len -= removed_bytes + removed_seps * self.line_ending.byte_len();
        self.char_count -= removed_chars + removed_seps * self.line_ending.char_len();
    }

    fn insert_normalized(&mut self, pos: Position, text: &str) -> Position {
        if text.is_empty() {
            return pos;
        }

        if !text.contains('\n') {
            let rev = self.alloc_line_rev();
            let line = &mut self.lines[pos.line];
            let byte_idx = line.byte_index(pos.col);
            let added_chars = text.chars().count();
            let added_bytes = text.len();
            line.replace_bytes(byte_idx..byte_idx, text, rev);
            line.char_len += added_chars;
            self.byte_len += added_bytes;
            self.char_count += added_chars;
            return Position::new(pos.line, pos.col + added_chars);
        }

        let parts: Vec<&str> = text.split('\n').collect();
        let added_seps = parts.len() - 1;

        let split_byte = self.lines[pos.line].byte_index(pos.col);
        let tail = Zeroizing::new(self.lines[pos.line].as_str()[split_byte..].to_owned());
        let tail_chars = self.lines[pos.line].char_len - pos.col;

        let first_part = parts[0];
        let first_part_chars = first_part.chars().count();
        let rev = self.alloc_line_rev();
        {
            let first = &mut self.lines[pos.line];
            let first_len = first.as_str().len();
            first.replace_bytes(split_byte..first_len, first_part, rev);
            first.char_len = pos.col + first_part_chars;
        }

        let mut added_content_bytes = first_part.len();
        let mut added_content_chars = first_part_chars;

        let mut new_lines = Vec::with_capacity(added_seps);
        for &part in &parts[1..parts.len() - 1] {
            let line_rev = self.alloc_line_rev();
            let line = NoteLine::new(part.to_owned(), line_rev);
            added_content_bytes += line.as_str().len();
            added_content_chars += line.char_len;
            new_lines.push(line);
        }

        let last_part = parts[parts.len() - 1];
        let last_part_chars = last_part.chars().count();
        added_content_bytes += last_part.len();
        added_content_chars += last_part_chars;

        let mut last_string = String::with_capacity(last_part.len() + tail.len());
        last_string.push_str(last_part);
        last_string.push_str(&tail);
        let last_rev = self.alloc_line_rev();
        let last_line = NoteLine {
            text: Arc::new(LineText(last_string)),
            char_len: last_part_chars + tail_chars,
            rev: last_rev,
        };
        new_lines.push(last_line);

        self.lines.splice(pos.line + 1..pos.line + 1, new_lines);

        self.byte_len += added_content_bytes + added_seps * self.line_ending.byte_len();
        self.char_count += added_content_chars + added_seps * self.line_ending.char_len();

        Position::new(pos.line + added_seps, last_part_chars)
    }
}

fn detect_line_ending(s: &str) -> LineEnding {
    let mut has_crlf = false;
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            if i > 0 && bytes[i - 1] == b'\r' {
                has_crlf = true;
            } else {
                return LineEnding::Lf;
            }
        }
    }
    if has_crlf {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    }
}

fn normalize_input(s: &str) -> Zeroizing<String> {
    if !s.contains('\r') {
        return Zeroizing::new(s.to_owned());
    }
    let mut out = Zeroizing::new(String::with_capacity(s.len()));
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash;

    #[test]
    fn empty_and_basic_construction() {
        let empty = NoteText::new();
        assert_eq!(empty.line_count(), 1);
        assert_eq!(empty.char_count(), 0);
        assert_eq!(empty.byte_len(), 0);
        assert!(empty.is_empty());
        assert_eq!(empty.to_string_lossy(), "");

        let text = NoteText::from_str("hello\ncafé 📝\n");
        assert_eq!(text.line_count(), 3);
        assert_eq!(text.line_str(0), "hello");
        assert_eq!(text.line_str(1), "café 📝");
        assert_eq!(text.line_str(2), "");
        assert_eq!(text.char_count(), "hello\ncafé 📝\n".chars().count());
        assert_eq!(text.byte_len(), "hello\ncafé 📝\n".len());
        assert_eq!(text.to_string_lossy(), "hello\ncafé 📝\n");
    }

    #[test]
    fn preserves_crlf_line_endings_and_fingerprint() {
        let raw = "first\r\nsecond\r\nthird";
        let note = NoteText::from_str(raw);
        assert_eq!(note.line_ending(), LineEnding::CrLf);
        assert_eq!(note.line_count(), 3);
        assert_eq!(note.line_str(0), "first");
        assert_eq!(note.byte_len(), raw.len());
        assert_eq!(note.char_count(), raw.chars().count());
        assert_eq!(note.to_string_lossy(), raw);
        assert_eq!(note.fingerprint(), hash::fingerprint(&[raw.as_bytes()]));
    }

    #[test]
    fn single_and_multiline_insert_delete_undo_redo() {
        let mut note = NoteText::from_str("ab\ncd");
        let op1 = note.insert_str(Position::new(0, 1), "é📝");
        assert_eq!(note.to_string_lossy(), "aé📝b\ncd");
        assert_eq!(op1.new_end, Position::new(0, 3));
        assert_eq!(note.char_count(), "aé📝b\ncd".chars().count());
        assert_eq!(note.byte_len(), "aé📝b\ncd".len());

        let op2 = note.insert_str(Position::new(0, 2), "X\nY\nZ");
        assert_eq!(note.to_string_lossy(), "aéX\nY\nZ📝b\ncd");
        assert_eq!(op2.new_end, Position::new(2, 1));
        assert_eq!(note.line_count(), 4);
        assert_eq!(note.char_count(), "aéX\nY\nZ📝b\ncd".chars().count());
        assert_eq!(note.byte_len(), "aéX\nY\nZ📝b\ncd".len());

        let op3 = note.delete_range(TextRange::new(Position::new(0, 2), Position::new(2, 2)));
        assert_eq!(note.to_string_lossy(), "aéb\ncd");
        assert_eq!(note.line_count(), 2);
        assert_eq!(note.char_count(), "aéb\ncd".chars().count());
        assert_eq!(note.byte_len(), "aéb\ncd".len());

        note.undo_op(&op3);
        assert_eq!(note.to_string_lossy(), "aéX\nY\nZ📝b\ncd");
        note.undo_op(&op2);
        assert_eq!(note.to_string_lossy(), "aé📝b\ncd");
        note.undo_op(&op1);
        assert_eq!(note.to_string_lossy(), "ab\ncd");

        note.redo_op(&op1);
        note.redo_op(&op2);
        note.redo_op(&op3);
        assert_eq!(note.to_string_lossy(), "aéb\ncd");
    }

    #[test]
    fn cow_clone_shares_untouched_lines() {
        let mut a = NoteText::from_str("line 0\nline 1\nline 2");
        let b = a.clone();
        assert!(Arc::ptr_eq(&a.lines[0].text, &b.lines[0].text));
        assert!(Arc::ptr_eq(&a.lines[1].text, &b.lines[1].text));
        assert!(Arc::ptr_eq(&a.lines[2].text, &b.lines[2].text));

        a.insert_str(Position::new(1, 6), "!");
        assert!(Arc::ptr_eq(&a.lines[0].text, &b.lines[0].text));
        assert!(!Arc::ptr_eq(&a.lines[1].text, &b.lines[1].text));
        assert!(Arc::ptr_eq(&a.lines[2].text, &b.lines[2].text));
        assert_ne!(a, b);
    }

    #[test]
    fn equality_ignores_line_revisions() {
        let mut a = NoteText::from_str("hello");
        let b = NoteText::from_str("hello");
        a.insert_str(Position::new(0, 5), "!");
        a.delete_range(TextRange::new(Position::new(0, 5), Position::new(0, 6)));
        assert_eq!(a, b);
        assert_ne!(a.line_rev(0), b.line_rev(0));
    }

    #[test]
    fn single_line_crlf_equals_lf_after_removing_newlines() {
        let mut note = NoteText::from_str("abc\r\ndef");
        assert_eq!(note.line_ending(), LineEnding::CrLf);
        note.delete_range(TextRange::new(Position::new(0, 3), Position::new(1, 3)));
        assert_eq!(note.to_string_lossy(), "abc");
        let reloaded = NoteText::from_str("abc");
        assert_eq!(note, reloaded);
        assert_eq!(note.fingerprint(), reloaded.fingerprint());
    }

    #[test]
    fn preserves_trailing_cr_in_crlf_file() {
        let raw = "a\r\nb\r";
        let note = NoteText::from_str(raw);
        assert_eq!(note.line_ending(), LineEnding::CrLf);
        assert_eq!(note.line_count(), 2);
        assert_eq!(note.line_str(0), "a");
        assert_eq!(note.line_str(1), "b\r");
        assert_eq!(note.to_string_lossy(), raw);
        assert_eq!(note.fingerprint(), hash::fingerprint(&[raw.as_bytes()]));
    }
}
