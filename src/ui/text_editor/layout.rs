use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui;
use eframe::egui::text::{CCursor, LayoutJob};

use crate::state::note_text::{NoteText, Position};

struct CachedLine {
    line_rev: u64,
    galley: Arc<egui::Galley>,
    last_used_frame: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct VisualCursor {
    pub pos: Position,
    pub prefer_next_row: bool,
}

impl VisualCursor {
    pub const fn new(pos: Position, prefer_next_row: bool) -> Self {
        Self {
            pos,
            prefer_next_row,
        }
    }
}

pub struct LineLayoutCache {
    entries: HashMap<usize, CachedLine>,
    font_size: f32,
    wrap_width: f32,
    pixels_per_point: f32,
    color: egui::Color32,
    word_wrap: bool,
    frame_counter: u64,

    // Cached document geometry so scrolling, hit-testing, and content_size
    // avoid O(N) HashMap scans and never jump when off-screen Galleys are evicted.
    metrics_doc_rev: Option<u64>,
    line_heights: Vec<f32>,
    measured_revs: Vec<u64>,
    prefix_y: Vec<f32>,
    prefix_y_dirty: bool,
    max_chars: usize,
    max_measured_width: f32,
}

impl Default for LineLayoutCache {
    fn default() -> Self {
        Self::new()
    }
}

impl LineLayoutCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            font_size: 0.0,
            wrap_width: 0.0,
            pixels_per_point: 0.0,
            color: egui::Color32::TRANSPARENT,
            word_wrap: true,
            frame_counter: 0,
            metrics_doc_rev: None,
            line_heights: Vec::new(),
            measured_revs: Vec::new(),
            prefix_y: Vec::new(),
            prefix_y_dirty: false,
            max_chars: 0,
            max_measured_width: 0.0,
        }
    }

    pub fn word_wrap(&self) -> bool {
        self.word_wrap
    }

    pub fn begin_frame(
        &mut self,
        font_size: f32,
        wrap_width: f32,
        pixels_per_point: f32,
        color: egui::Color32,
        word_wrap: bool,
    ) {
        let wrap_changed = word_wrap != self.word_wrap
            || (word_wrap && (wrap_width - self.wrap_width).abs() > 0.5);
        if (font_size - self.font_size).abs() > f32::EPSILON
            || (pixels_per_point - self.pixels_per_point).abs() > f32::EPSILON
            || wrap_changed
            || color != self.color
        {
            self.entries.clear();
            self.measured_revs.clear();
            self.line_heights.clear();
            self.prefix_y.clear();
            self.prefix_y_dirty = false;
            self.metrics_doc_rev = None;
            self.max_measured_width = 0.0;
            self.font_size = font_size;
            self.wrap_width = wrap_width;
            self.pixels_per_point = pixels_per_point;
            self.color = color;
            self.word_wrap = word_wrap;
        }
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }

    /// Synchronizes cached heights, prefix sums, and max line width when `doc` changed.
    /// O(1) when `doc.doc_rev()` has not changed since the previous call.
    pub fn sync_metrics(&mut self, doc: &NoteText, row_height: f32, cols_per_line: usize) {
        let rev = doc.doc_rev();
        if self.metrics_doc_rev == Some(rev)
            && (!self.word_wrap || self.line_heights.len() == doc.line_count())
        {
            return;
        }
        self.metrics_doc_rev = Some(rev);

        let line_count = doc.line_count();
        if !self.word_wrap {
            let mut max_chars = 0usize;
            for i in 0..line_count {
                max_chars = max_chars.max(doc.line_char_len(i));
            }
            self.max_chars = max_chars;
            // Recompute max_measured_width from still-valid cached lines so deleting
            // a wide line shrinks horizontal scroll bounds.
            let mut max_w = 0.0f32;
            for (&idx, entry) in &self.entries {
                if idx < line_count && entry.line_rev == doc.line_rev(idx) {
                    max_w = max_w.max(entry.galley.size().x);
                }
            }
            self.max_measured_width = max_w;
            self.line_heights.clear();
            self.measured_revs.clear();
            self.prefix_y.clear();
            self.prefix_y_dirty = false;
            return;
        }

        let cols = cols_per_line.max(1);
        self.line_heights.resize(line_count, row_height);
        self.measured_revs.resize(line_count, 0);
        self.prefix_y.clear();
        self.prefix_y.reserve(line_count + 1);
        let mut acc = 0.0f32;
        self.prefix_y.push(0.0);

        for i in 0..line_count {
            let line_rev = doc.line_rev(i);
            let h = if self.measured_revs[i] == line_rev {
                self.line_heights[i]
            } else {
                self.measured_revs[i] = 0;
                let chars = doc.line_char_len(i).max(1);
                chars.div_ceil(cols) as f32 * row_height
            };
            self.line_heights[i] = h;
            acc += h;
            self.prefix_y.push(acc);
        }
        self.prefix_y_dirty = false;
    }

    pub fn flush_prefix_y(&mut self) -> bool {
        if !self.prefix_y_dirty || !self.word_wrap {
            return false;
        }
        self.prefix_y_dirty = false;
        self.prefix_y.clear();
        self.prefix_y.reserve(self.line_heights.len() + 1);
        let mut acc = 0.0f32;
        self.prefix_y.push(0.0);
        for &h in &self.line_heights {
            acc += h;
            self.prefix_y.push(acc);
        }
        true
    }

    pub fn get_or_layout(
        &mut self,
        ui: &egui::Ui,
        doc: &NoteText,
        line_idx: usize,
        row_height: f32,
    ) -> Arc<egui::Galley> {
        let rev = doc.line_rev(line_idx);
        if let Some(entry) = self.entries.get_mut(&line_idx) {
            if entry.line_rev == rev {
                entry.last_used_frame = self.frame_counter;
                let galley = Arc::clone(&entry.galley);
                self.record_measured(line_idx, rev, &galley, row_height);
                return galley;
            }
        }

        let max_width = if self.word_wrap {
            self.wrap_width.max(1.0)
        } else {
            f32::INFINITY
        };
        let mut job = LayoutJob::simple(
            doc.line_str(line_idx).to_owned(),
            egui::FontId::monospace(self.font_size),
            self.color,
            max_width,
        );
        job.wrap.max_width = max_width;
        job.keep_trailing_whitespace = true;

        let galley = ui.painter().layout_job(job);
        self.record_measured(line_idx, rev, &galley, row_height);

        self.entries.insert(
            line_idx,
            CachedLine {
                line_rev: rev,
                galley: Arc::clone(&galley),
                last_used_frame: self.frame_counter,
            },
        );
        galley
    }

    fn record_measured(
        &mut self,
        line_idx: usize,
        rev: u64,
        galley: &egui::Galley,
        row_height: f32,
    ) {
        if !self.word_wrap {
            self.max_measured_width = self.max_measured_width.max(galley.size().x);
        } else if line_idx < self.line_heights.len() && self.measured_revs[line_idx] != rev {
            let measured_h = galley.size().y.max(row_height);
            let old_h = self.line_heights[line_idx];
            self.measured_revs[line_idx] = rev;
            if (measured_h - old_h).abs() > 0.01 {
                self.line_heights[line_idx] = measured_h;
                self.prefix_y_dirty = true;
            }
        }
    }

    pub fn evict_stale(&mut self) {
        let current = self.frame_counter;
        self.entries
            .retain(|_, entry| current.wrapping_sub(entry.last_used_frame) <= 2);
    }

    pub fn clear_galleys(&mut self) {
        self.entries.clear();
    }

    pub fn content_size(
        &self,
        doc: &NoteText,
        min_size: egui::Vec2,
        row_height: f32,
        char_width: f32,
    ) -> egui::Vec2 {
        let line_count = doc.line_count();
        if !self.word_wrap {
            let est_width = (self.max_chars as f32 * char_width) + char_width * 2.0;
            let measured_width = self.max_measured_width + char_width * 2.0;
            let width = est_width.max(measured_width).max(min_size.x);
            let height = (line_count as f32 * row_height).max(min_size.y);
            return egui::vec2(width, height);
        }

        let total_height = self
            .prefix_y
            .last()
            .copied()
            .unwrap_or(line_count as f32 * row_height);
        egui::vec2(self.wrap_width.max(1.0), total_height.max(min_size.y))
    }

    pub fn visible_lines(
        &self,
        doc: &NoteText,
        viewport: egui::Rect,
        row_height: f32,
    ) -> (usize, usize, f32) {
        let line_count = doc.line_count();
        if line_count == 0 {
            return (0, 0, 0.0);
        }

        if !self.word_wrap || self.prefix_y.len() != line_count + 1 {
            let first = ((viewport.min.y / row_height).floor().max(0.0) as usize)
                .min(line_count - 1);
            let last = (((viewport.max.y / row_height).ceil().max(0.0) as usize) + 1)
                .min(line_count);
            return (
                first,
                last.max(first + 1).min(line_count),
                first as f32 * row_height,
            );
        }

        // O(log N) binary search over prefix sums.
        let first = self
            .prefix_y
            .partition_point(|&y| y <= viewport.min.y)
            .saturating_sub(1)
            .min(line_count - 1);
        let last = self
            .prefix_y
            .partition_point(|&y| y < viewport.max.y)
            .max(first + 1)
            .min(line_count);
        (first, last, self.prefix_y[first])
    }

    pub fn line_y(&self, doc: &NoteText, target_line: usize, row_height: f32) -> f32 {
        let target_line = target_line.min(doc.line_count().saturating_sub(1));
        if !self.word_wrap || self.prefix_y.len() != doc.line_count() + 1 {
            return target_line as f32 * row_height;
        }
        self.prefix_y[target_line]
    }

    pub fn pos_from_point(
        &mut self,
        ui: &egui::Ui,
        doc: &NoteText,
        origin: egui::Pos2,
        point: egui::Pos2,
        row_height: f32,
    ) -> (Position, bool) {
        let local_x = (point.x - origin.x).max(0.0);
        let local_y = (point.y - origin.y).max(0.0);
        let line_count = doc.line_count();

        let (line_idx, line_top) = if !self.word_wrap || self.prefix_y.len() != line_count + 1 {
            let idx = ((local_y / row_height).floor() as usize).min(line_count - 1);
            (idx, idx as f32 * row_height)
        } else {
            let idx = self
                .prefix_y
                .partition_point(|&y| y <= local_y)
                .saturating_sub(1)
                .min(line_count - 1);
            (idx, self.prefix_y[idx])
        };

        let galley = self.get_or_layout(ui, doc, line_idx, row_height);
        let ccursor = galley.cursor_from_pos(egui::vec2(local_x, (local_y - line_top).max(0.0)));
        (
            Position::new(line_idx, ccursor.index.0.min(doc.line_char_len(line_idx))),
            ccursor.prefer_next_row,
        )
    }

    pub fn cursor_rect(
        &mut self,
        ui: &egui::Ui,
        doc: &NoteText,
        origin: egui::Pos2,
        pos: Position,
        prefer_next_row: bool,
        row_height: f32,
    ) -> egui::Rect {
        let pos = doc.clamp_position(pos);
        let line_top = self.line_y(doc, pos.line, row_height);
        let galley = self.get_or_layout(ui, doc, pos.line, row_height);
        let mut rect = galley.pos_from_cursor(make_ccursor(pos.col, prefer_next_row));
        if rect.height() < 1.0 {
            rect.max.y = rect.min.y + row_height;
        }
        rect.translate(origin.to_vec2() + egui::vec2(0.0, line_top))
    }

    pub fn move_vertical(
        &mut self,
        ui: &egui::Ui,
        doc: &NoteText,
        cursor: VisualCursor,
        delta_rows: isize,
        preferred_x: &mut Option<f32>,
        row_height: f32,
    ) -> (Position, bool) {
        let pos = cursor.pos;
        let prefer_next_row = cursor.prefer_next_row;
        if delta_rows == 0 {
            return (pos, prefer_next_row);
        }
        let galley = self.get_or_layout(ui, doc, pos.line, row_height);
        let cursor_rect = galley.pos_from_cursor(make_ccursor(pos.col, prefer_next_row));
        let target_x = *preferred_x.get_or_insert(cursor_rect.min.x);

        // Fast O(1) jump when word_wrap is off (every line is exactly 1 visual row).
        if !self.word_wrap {
            let last_line = doc.line_count().saturating_sub(1) as isize;
            let target_signed = pos.line as isize + delta_rows;
            if target_signed < 0 {
                return (Position::new(0, 0), false);
            }
            if target_signed > last_line {
                return (doc.end_position(), false);
            }
            let target_line = target_signed as usize;
            let target_galley = self.get_or_layout(ui, doc, target_line, row_height);
            let ccursor = target_galley.cursor_from_pos(egui::vec2(target_x, row_height * 0.5));
            return (
                Position::new(
                    target_line,
                    ccursor.index.0.min(doc.line_char_len(target_line)),
                ),
                false,
            );
        }

        let mut current_line = pos.line;
        let mut current_galley = galley;
        let mut current_row = find_visual_row(&current_galley, cursor_rect.center().y);
        let mut remaining = delta_rows;

        while remaining < 0 {
            if current_row > 0 {
                let step = (-remaining as usize).min(current_row);
                current_row -= step;
                remaining += step as isize;
            } else if current_line > 0 {
                current_line -= 1;
                current_galley = self.get_or_layout(ui, doc, current_line, row_height);
                current_row = current_galley.rows.len().saturating_sub(1);
                remaining += 1;
            } else {
                return (Position::new(0, 0), false);
            }
        }

        while remaining > 0 {
            let last_row = current_galley.rows.len().saturating_sub(1);
            if current_row < last_row {
                let step = (remaining as usize).min(last_row - current_row);
                current_row += step;
                remaining -= step as isize;
            } else if current_line + 1 < doc.line_count() {
                current_line += 1;
                current_galley = self.get_or_layout(ui, doc, current_line, row_height);
                current_row = 0;
                remaining -= 1;
            } else {
                return (doc.end_position(), false);
            }
        }

        let row_y = current_galley
            .rows
            .get(current_row)
            .map_or(current_row as f32 * row_height + row_height * 0.5, |r| {
                r.rect().center().y
            });
        let ccursor = current_galley.cursor_from_pos(egui::vec2(target_x, row_y));
        (
            Position::new(
                current_line,
                ccursor.index.0.min(doc.line_char_len(current_line)),
            ),
            ccursor.prefer_next_row,
        )
    }

    pub fn visual_line_start(
        &mut self,
        ui: &egui::Ui,
        doc: &NoteText,
        pos: Position,
        prefer_next_row: bool,
        row_height: f32,
    ) -> (Position, bool) {
        if !self.word_wrap {
            return (Position::new(pos.line, 0), false);
        }
        let galley = self.get_or_layout(ui, doc, pos.line, row_height);
        let cursor_rect = galley.pos_from_cursor(make_ccursor(pos.col, prefer_next_row));
        let row_idx = find_visual_row(&galley, cursor_rect.center().y);
        let mut col = 0usize;
        for row in galley.rows.iter().take(row_idx) {
            col += row.char_count_excluding_newline().0;
        }
        (Position::new(pos.line, col), row_idx > 0)
    }

    pub fn visual_line_end(
        &mut self,
        ui: &egui::Ui,
        doc: &NoteText,
        pos: Position,
        prefer_next_row: bool,
        row_height: f32,
    ) -> (Position, bool) {
        if !self.word_wrap {
            return (Position::new(pos.line, doc.line_char_len(pos.line)), false);
        }
        let galley = self.get_or_layout(ui, doc, pos.line, row_height);
        let cursor_rect = galley.pos_from_cursor(make_ccursor(pos.col, prefer_next_row));
        let row_idx = find_visual_row(&galley, cursor_rect.center().y);
        let mut col = 0usize;
        for row in galley.rows.iter().take(row_idx + 1) {
            col += row.char_count_excluding_newline().0;
        }
        (
            Position::new(pos.line, col.min(doc.line_char_len(pos.line))),
            false,
        )
    }
}

pub(super) fn make_ccursor(col: usize, prefer_next_row: bool) -> CCursor {
    let mut c = CCursor::new(col);
    c.prefer_next_row = prefer_next_row;
    c
}

fn find_visual_row(galley: &egui::Galley, y: f32) -> usize {
    for (idx, row) in galley.rows.iter().enumerate() {
        let rect = row.rect();
        if y <= rect.max.y || idx + 1 == galley.rows.len() {
            return idx;
        }
    }
    0
}
