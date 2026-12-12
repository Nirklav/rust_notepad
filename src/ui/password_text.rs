use std::borrow::Cow;
use std::fmt;
use std::ops::Range;
use druid::Data;
use druid::piet::{TextStorage as PietTextStorage};
use druid::text::{EditableText, StringCursor, TextStorage};
use zeroize::{Zeroize, Zeroizing};

#[derive(Data, Clone, PartialEq)]
pub struct PasswordText {
    clear: String,
    hidden: String
}

const PASSWORD_CHAR: char = '●';

impl fmt::Debug for PasswordText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PasswordText { .. }")
    }
}

impl Drop for PasswordText {
    fn drop(&mut self) {
        self.clear.zeroize();
    }
}

impl PasswordText {
    pub fn new() -> Self {
        PasswordText {
            clear: String::new(),
            hidden: String::new()
        }
    }

    pub fn value(&self) -> &str {
        &self.clear
    }

    pub fn clear(&mut self) {
        self.clear.zeroize();
        self.hidden.clear();
    }

    fn set_hidden(&mut self) {
        let target_len = self.clear
            .chars()
            .count();

        loop {
            let actual_len = self.hidden
                .chars()
                .count();

            match actual_len {
                x if x < target_len => self.hidden.push(PASSWORD_CHAR),
                x if x > target_len => { self.hidden.pop(); },
                _ => break
            };
        }
    }
}

impl EditableText for PasswordText {
    fn cursor(&self, position: usize) -> Option<StringCursor<'_>> {
        <String as EditableText>::cursor(&self.hidden, position)
    }

    fn edit(&mut self, range: Range<usize>, new: impl Into<String>) {
        let new = Zeroizing::new(new.into());
        let password_char_len = PASSWORD_CHAR.len_utf8();
        let symbols_start_index = range.start / password_char_len;
        let symbols_end_index = range.end / password_char_len;
        let mut start_index = 0;
        let mut end_index = 0;

        for (index, char) in self.clear.chars().enumerate() {
            let len = char.len_utf8();

            if symbols_start_index > index {
                start_index += len;
            }

            if symbols_end_index > index {
                end_index += len;
            }
        }

        // Assemble the updated value separately so shrinking or growing the
        // password cannot leave bytes in the previous allocation.
        let replaced = &self.clear[start_index..end_index];
        let mut updated = String::with_capacity(self.clear.len() - replaced.len() + new.len());
        updated.push_str(&self.clear[..start_index]);
        updated.push_str(&new);
        updated.push_str(&self.clear[end_index..]);
        self.clear.zeroize();
        self.clear = updated;
        self.set_hidden();
    }

    fn slice(&self, range: Range<usize>) -> Option<Cow<'_, str>> {
        <String as EditableText>::slice(&self.hidden, range)
    }

    fn len(&self) -> usize {
        <String as EditableText>::len(&self.hidden)
    }

    fn prev_word_offset(&self, offset: usize) -> Option<usize> {
        <String as EditableText>::prev_word_offset(&self.hidden, offset)
    }

    fn next_word_offset(&self, offset: usize) -> Option<usize> {
        <String as EditableText>::next_word_offset(&self.hidden, offset)
    }

    fn prev_grapheme_offset(&self, offset: usize) -> Option<usize> {
        <String as EditableText>::prev_grapheme_offset(&self.hidden, offset)
    }

    fn next_grapheme_offset(&self, offset: usize) -> Option<usize> {
        <String as EditableText>::next_grapheme_offset(&self.hidden, offset)
    }

    fn prev_codepoint_offset(&self, offset: usize) -> Option<usize> {
        <String as EditableText>::prev_codepoint_offset(&self.hidden, offset)
    }

    fn next_codepoint_offset(&self, offset: usize) -> Option<usize> {
        <String as EditableText>::next_codepoint_offset(&self.hidden, offset)
    }

    fn preceding_line_break(&self, offset: usize) -> usize {
        <String as EditableText>::preceding_line_break(&self.hidden, offset)
    }

    fn next_line_break(&self, offset: usize) -> usize {
        <String as EditableText>::next_line_break(&self.hidden, offset)
    }

    fn is_empty(&self) -> bool {
        <String as EditableText>::is_empty(&self.hidden)
    }

    fn from_str(s: &str) -> Self {
        let mut text = PasswordText {
            clear: <String as EditableText>::from_str(s),
            hidden: String::new()
        };
        text.set_hidden();
        text
    }
}

impl PietTextStorage for PasswordText {
    fn as_str(&self) -> &str {
        &self.hidden
    }
}

impl TextStorage for PasswordText {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_keeps_the_clear_value_and_mask_in_sync() {
        let mut password = PasswordText::from_str("é📝z");
        let width = PASSWORD_CHAR.len_utf8();
        password.edit(width..2 * width, "→b");
        assert_eq!(password.value(), "é→bz");
        assert_eq!(password.as_str(), "●●●●");
        assert_eq!(format!("{password:?}"), "PasswordText { .. }");

        password.edit(0..2 * width, "");
        assert_eq!(password.value(), "bz");
        assert_eq!(password.as_str(), "●●");

        password.clear();
        assert_eq!(password.value(), "");
        assert_eq!(password.as_str(), "");
    }
}
