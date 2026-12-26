mod input;
mod layout;
mod state;
mod undo;

use eframe::egui;
use eframe::egui::text::CCursor;

use crate::state::note_text::{NoteText, TextRange};

pub use state::EditorState;

use input::InputContext;

pub struct TextEditorConfig {
    pub id_salt: u64,
    pub font_size: f32,
    pub word_wrap: bool,
    pub interactive: bool,
    pub text_color: egui::Color32,
}

pub fn show(
    ui: &mut egui::Ui,
    doc: &mut NoteText,
    state: &mut EditorState,
    config: TextEditorConfig,
) -> egui::Response {
    state.clamp(doc);

    let font_id = egui::FontId::monospace(config.font_size);
    let (row_height, char_width) = ui.fonts_mut(|f| {
        (
            f.row_height(&font_id).max(1.0),
            f.glyph_width(&font_id, 'm').max(1.0),
        )
    });

    let mut scroll = if config.word_wrap {
        egui::ScrollArea::vertical()
    } else {
        egui::ScrollArea::both()
    };
    if state.reset_scroll {
        state.reset_scroll = false;
        scroll = scroll
            .vertical_scroll_offset(0.0)
            .horizontal_scroll_offset(0.0);
    }

    let mut editor_response: Option<egui::Response> = None;

    scroll
        .id_salt(("note_scroll", config.id_salt))
        .auto_shrink([false, false])
        .show_viewport(ui, |ui, viewport| {
            let viewport_size = viewport.size();
            let wrap_width = viewport_size.x.max(1.0);
            let cols_per_line = (wrap_width / char_width).floor().max(1.0) as usize;
            let editor_id = ui.make_persistent_id(("note_editor", config.id_salt));

            state.layout_cache.begin_frame(
                config.font_size,
                wrap_width,
                ui.ctx().pixels_per_point(),
                config.text_color,
                config.word_wrap,
            );
            state
                .layout_cache
                .sync_metrics(doc, row_height, cols_per_line);

            if !config.interactive && ui.memory(|m| m.has_focus(editor_id)) {
                ui.memory_mut(|m| m.surrender_focus(editor_id));
                state.ime_preedit = None;
            }

            // Process keyboard/text events BEFORE allocating content_size so
            // newly added lines/chars expand `rect` and `scroll_to_rect` in the same frame.
            let page_rows = ((viewport_size.y / row_height).floor().max(1.0) as isize).max(1);
            let mut doc_changed = false;
            if config.interactive && ui.memory(|m| m.has_focus(editor_id)) {
                let ctx_info = InputContext {
                    row_height,
                    page_rows,
                };
                if input::handle_events(ui, doc, state, &ctx_info) {
                    doc_changed = true;
                    state.clamp(doc);
                    state
                        .layout_cache
                        .sync_metrics(doc, row_height, cols_per_line);
                }
            }

            // Pre-layout the cursor line before computing content_size when scrolling
            // to cursor or after edits so wrapped/wide lines are measured accurately.
            if doc_changed || state.scroll_to_cursor > 0 {
                let _ = state
                    .layout_cache
                    .get_or_layout(ui, doc, state.cursor.line, row_height);
                state.layout_cache.flush_prefix_y();
            }

            let content_size = state.layout_cache.content_size(
                doc,
                viewport_size,
                row_height,
                char_width,
            );

            let (_, rect) = ui.allocate_space(content_size);
            let response = ui.interact(
                rect,
                editor_id,
                if config.interactive {
                    egui::Sense::click_and_drag()
                } else {
                    egui::Sense::hover()
                },
            );

            if config.interactive {
                input::handle_pointer(ui, doc, state, &response, rect.min, row_height);
            }

            let has_focus = config.interactive && ui.memory(|m| m.has_focus(editor_id));
            if has_focus {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        editor_id,
                        egui::EventFilter {
                            tab: true,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            escape: false,
                        },
                    );
                });
            } else {
                state.ime_preedit = None;
            }

            let (first_line, last_line, first_y) =
                state.layout_cache.visible_lines(doc, viewport, row_height);

            let clip_rect = rect.intersect(ui.clip_rect());
            let painter = ui.painter_at(clip_rect.expand(1.0));
            let selection = state.selection();
            let selection_fill = ui.visuals().selection.bg_fill;

            let mut y = first_y;
            let mut line_idx = first_line;
            while line_idx < last_line || (y < viewport.max.y && line_idx < doc.line_count()) {
                let galley = state
                    .layout_cache
                    .get_or_layout(ui, doc, line_idx, row_height);
                let line_pos = rect.min + egui::vec2(0.0, y);

                if let Some(sel) = selection {
                    paint_line_selection(
                        &painter,
                        &galley,
                        line_pos,
                        line_idx,
                        doc.line_char_len(line_idx),
                        sel,
                        selection_fill,
                        row_height,
                        char_width,
                    );
                }

                painter.galley(line_pos, galley.clone(), config.text_color);
                y += if config.word_wrap {
                    galley.size().y.max(row_height)
                } else {
                    row_height
                };
                line_idx += 1;
            }

            let heights_changed = state.layout_cache.flush_prefix_y();
            let updated_size = state.layout_cache.content_size(
                doc,
                viewport_size,
                row_height,
                char_width,
            );
            let size_changed = heights_changed
                || (updated_size.x - content_size.x).abs() > 0.5
                || (updated_size.y - content_size.y).abs() > 0.5;
            if size_changed {
                ui.ctx().request_repaint();
            }

            let cursor_rect = state.layout_cache.cursor_rect(
                ui,
                doc,
                rect.min,
                state.cursor,
                state.prefer_next_row,
                row_height,
            );

            if state.scroll_to_cursor > 0 {
                ui.scroll_to_rect(cursor_rect.expand(4.0), None);
                if !size_changed && clip_rect.contains_rect(cursor_rect) {
                    state.scroll_to_cursor = 0;
                } else {
                    state.scroll_to_cursor -= 1;
                    if state.scroll_to_cursor > 0 {
                        ui.ctx().request_repaint();
                    }
                }
            }

            if has_focus {
                if let Some(preedit) = state.ime_preedit.as_deref() {
                    paint_ime_preedit(&painter, ui, cursor_rect.min, preedit, &font_id, config.text_color);
                }

                let now = ui.input(|i| i.time);
                let viewport_focused = ui.input(|i| i.focused);
                if viewport_focused {
                    paint_cursor(&painter, ui, cursor_rect, now - state.last_interaction_time);
                }

                let to_global = ui
                    .ctx()
                    .layer_transform_to_global(ui.layer_id())
                    .unwrap_or_default();
                ui.output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        purpose: egui::IMEPurpose::Normal,
                        rect: to_global * clip_rect,
                        cursor_rect: to_global * cursor_rect,
                        should_interrupt_composition: false,
                    });
                });
            }

            state.layout_cache.evict_stale();

            if config.interactive {
                let ctx = ui.ctx().clone();
                let has_selection = state.selection().is_some();
                response.context_menu(|ui| {
                    if ui
                        .add_enabled(has_selection, egui::Button::new("Cut"))
                        .clicked()
                    {
                        ui.memory_mut(|m| m.request_focus(editor_id));
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestCut);
                        ui.close();
                    }
                    if ui
                        .add_enabled(has_selection, egui::Button::new("Copy"))
                        .clicked()
                    {
                        ui.memory_mut(|m| m.request_focus(editor_id));
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
                        ui.close();
                    }
                    if ui.button("Paste").clicked() {
                        ui.memory_mut(|m| m.request_focus(editor_id));
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        ui.close();
                    }
                });
            }

            editor_response = Some(response);
        });

    editor_response.expect("ScrollArea viewport closure always executes")
}

#[allow(clippy::too_many_arguments)]
fn paint_line_selection(
    painter: &egui::Painter,
    galley: &egui::Galley,
    line_pos: egui::Pos2,
    line_idx: usize,
    line_char_len: usize,
    sel: TextRange,
    fill: egui::Color32,
    row_height: f32,
    char_width: f32,
) {
    if line_idx < sel.start.line || line_idx > sel.end.line {
        return;
    }

    let start_col = if line_idx == sel.start.line {
        sel.start.col
    } else {
        0
    };
    let end_col = if line_idx == sel.end.line {
        sel.end.col
    } else {
        line_char_len
    };
    let includes_newline = line_idx < sel.end.line;

    let mut row_start_char = 0usize;
    for row in &galley.rows {
        let row_chars = row.char_count_excluding_newline().0;
        let row_end_char = row_start_char + row_chars;

        let seg_start = start_col.max(row_start_char);
        let seg_end = end_col.min(row_end_char);

        if seg_start < seg_end || (includes_newline && row_end_char == line_char_len) {
            let x_min = if seg_start <= row_start_char {
                row.rect().min.x
            } else {
                galley
                    .pos_from_cursor(layout::make_ccursor(seg_start, true))
                    .min
                    .x
            };
            let mut x_max = if seg_end >= row_end_char {
                row.rect().max.x
            } else {
                galley.pos_from_cursor(CCursor::new(seg_end)).min.x
            };
            if includes_newline && row_end_char == line_char_len {
                x_max += char_width * 0.5;
            }
            let r = egui::Rect::from_min_max(
                line_pos + egui::vec2(x_min, row.rect().min.y),
                line_pos + egui::vec2(x_max, row.rect().max.y.max(row.rect().min.y + row_height)),
            );
            painter.rect_filled(r, 0.0, fill);
        }

        row_start_char = row_end_char;
    }

    if galley.rows.is_empty() && includes_newline {
        let r = egui::Rect::from_min_size(line_pos, egui::vec2(char_width * 0.5, row_height));
        painter.rect_filled(r, 0.0, fill);
    }
}

fn paint_ime_preedit(
    painter: &egui::Painter,
    ui: &egui::Ui,
    pos: egui::Pos2,
    preedit: &str,
    font_id: &egui::FontId,
    text_color: egui::Color32,
) {
    let galley = painter.layout_no_wrap(preedit.to_owned(), font_id.clone(), text_color);
    let bg_rect = egui::Rect::from_min_size(pos, galley.size());
    painter.rect_filled(bg_rect, 2.0, ui.visuals().extreme_bg_color);
    painter.galley(pos, galley, text_color);
    painter.line_segment(
        [
            egui::pos2(bg_rect.min.x, bg_rect.max.y),
            egui::pos2(bg_rect.max.x, bg_rect.max.y),
        ],
        egui::Stroke::new(1.0, text_color),
    );
}

fn paint_cursor(
    painter: &egui::Painter,
    ui: &egui::Ui,
    cursor_rect: egui::Rect,
    time_since_interaction: f64,
) {
    let half_period = 0.5;
    let phase = (time_since_interaction.max(0.0)) % (half_period * 2.0);
    let on = time_since_interaction < half_period || phase < half_period;
    if on {
        let x = cursor_rect.min.x;
        let stroke = ui.visuals().text_cursor.stroke;
        painter.line_segment(
            [
                egui::pos2(x, cursor_rect.min.y),
                egui::pos2(x, cursor_rect.max.y),
            ],
            stroke,
        );
    }
    let next_toggle = if phase < half_period {
        half_period - phase
    } else {
        half_period * 2.0 - phase
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(next_toggle.max(0.05)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::note_text::Position;

    fn run_frame(
        ctx: &egui::Context,
        raw_input: egui::RawInput,
        doc: &mut NoteText,
        state: &mut EditorState,
        word_wrap: bool,
    ) -> egui::Rect {
        let mut editor_rect = egui::Rect::NOTHING;
        let mut out = ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let resp = show(
                    ui,
                    doc,
                    state,
                    TextEditorConfig {
                        id_salt: 1,
                        font_size: 14.0,
                        word_wrap,
                        interactive: true,
                        text_color: egui::Color32::WHITE,
                    },
                );
                editor_rect = resp.rect;
            });
        });
        out.textures_delta.clear();
        editor_rect
    }

    #[test]
    fn wrapped_arrow_down_does_not_get_stuck_at_wrap_boundary() {
        let ctx = egui::Context::default();
        let mut doc = NoteText::from_str(&"a".repeat(120));
        let mut state = EditorState::new();

        let mut base = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(200.0, 200.0),
            )),
            ..Default::default()
        };

        // Frame 1: render and click at top-left to focus editor at (0, 0).
        let rect = run_frame(&ctx, base.clone(), &mut doc, &mut state, true);
        let click_pos = rect.min + egui::vec2(2.0, 4.0);
        base.events = vec![
            egui::Event::PointerMoved(click_pos),
            egui::Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        run_frame(&ctx, base.clone(), &mut doc, &mut state, true);
        base.events = vec![egui::Event::PointerButton {
            pos: click_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }];
        run_frame(&ctx, base.clone(), &mut doc, &mut state, true);
        assert_eq!(state.cursor, Position::new(0, 0));

        // Press ArrowDown twice — cursor column must strictly advance each time.
        let mut prev_col = state.cursor.col;
        for _ in 0..2 {
            base.events = vec![egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }];
            run_frame(&ctx, base.clone(), &mut doc, &mut state, true);
            assert!(
                state.cursor.col > prev_col,
                "cursor stuck at col {prev_col}, now {}",
                state.cursor.col
            );
            prev_col = state.cursor.col;
        }
    }

    #[test]
    fn enter_at_end_expands_content_rect_in_same_frame() {
        let ctx = egui::Context::default();
        let mut doc = NoteText::from_str(&(0..30).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"));
        let mut state = EditorState::new();

        let mut base = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 150.0),
            )),
            ..Default::default()
        };

        let rect_before = run_frame(&ctx, base.clone(), &mut doc, &mut state, false);
        let click_pos = rect_before.min + egui::vec2(4.0, 4.0);
        base.events = vec![
            egui::Event::PointerMoved(click_pos),
            egui::Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        run_frame(&ctx, base.clone(), &mut doc, &mut state, false);
        state.move_doc_end(&doc, false);

        base.events = vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let rect_after = run_frame(&ctx, base, &mut doc, &mut state, false);
        assert_eq!(doc.line_count(), 31);
        assert!(
            rect_after.height() > rect_before.height(),
            "rect height did not expand in same frame: before={}, after={}",
            rect_before.height(),
            rect_after.height()
        );
    }
}
