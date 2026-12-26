use eframe::egui;
use zeroize::Zeroizing;

use crate::state::note_text::NoteText;

use super::layout::VisualCursor;
use super::state::EditorState;
use super::undo::EditKind;

pub struct InputContext {
    pub row_height: f32,
    pub page_rows: isize,
}

pub fn handle_pointer(
    ui: &egui::Ui,
    doc: &NoteText,
    state: &mut EditorState,
    response: &egui::Response,
    origin: egui::Pos2,
    row_height: f32,
) {
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }

    let now = ui.input(|i| i.time);
    let shift = ui.input(|i| i.modifiers.shift);

    // Double/triple click fire on pointer release in egui 0.38.
    if response.triple_clicked() {
        ui.memory_mut(|m| m.request_focus(response.id));
        if let Some(pointer_pos) = response.interact_pointer_pos() {
            let (pos, _) = state
                .layout_cache
                .pos_from_point(ui, doc, origin, pointer_pos, row_height);
            state.select_line(doc, pos.line);
            state.last_interaction_time = now;
        }
        return;
    }

    if response.double_clicked() {
        ui.memory_mut(|m| m.request_focus(response.id));
        if let Some(pointer_pos) = response.interact_pointer_pos() {
            let (pos, _) = state
                .layout_cache
                .pos_from_point(ui, doc, origin, pointer_pos, row_height);
            state.select_word_at(doc, pos);
            state.last_interaction_time = now;
        }
        return;
    }

    if response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
        ui.memory_mut(|m| {
            m.request_focus(response.id);
            m.interrupt_ime();
        });
        state.ime_preedit = None;
        if let Some(pointer_pos) = response.interact_pointer_pos() {
            let (pos, prefer_next_row) = state
                .layout_cache
                .pos_from_point(ui, doc, origin, pointer_pos, row_height);
            state.preferred_x = None;
            state.move_to(pos, prefer_next_row, shift);
            state.last_interaction_time = now;
        }
    } else if response.dragged_by(egui::PointerButton::Primary) {
        if let Some(pointer_pos) = response.interact_pointer_pos() {
            let (pos, prefer_next_row) = state
                .layout_cache
                .pos_from_point(ui, doc, origin, pointer_pos, row_height);
            state.preferred_x = None;
            state.move_to(pos, prefer_next_row, true);
            state.request_scroll_to_cursor();
            state.last_interaction_time = now;
        }
    }
}

pub fn handle_events(
    ui: &egui::Ui,
    doc: &mut NoteText,
    state: &mut EditorState,
    ctx_info: &InputContext,
) -> bool {
    let now = ui.input(|i| i.time);
    let events: Vec<egui::Event> = ui.input(|i| {
        i.events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Paste(_)
                        | egui::Event::Text(_)
                        | egui::Event::Ime(_)
                        | egui::Event::Key { pressed: true, .. }
                )
            })
            .cloned()
            .collect()
    });
    let mut changed = false;

    for event in events {
        match event {
            egui::Event::Copy => {
                if let Some(selected) = state.selected_text(doc) {
                    ui.ctx().copy_text(selected.to_string());
                }
            }
            egui::Event::Cut => {
                if let Some(selected) = state.selected_text(doc) {
                    ui.ctx().copy_text(selected.to_string());
                    changed |= state.delete_selection(doc, now);
                }
            }
            egui::Event::Paste(text) => {
                state.ime_preedit = None;
                changed |= state.insert_text(doc, &text, EditKind::Other, now);
            }
            egui::Event::Text(text) => {
                if !text.is_empty() && !text.chars().all(|c| c.is_control()) {
                    state.ime_preedit = None;
                    let kind = if text.chars().count() == 1 && !text.contains('\n') {
                        EditKind::Typing
                    } else {
                        EditKind::Other
                    };
                    changed |= state.insert_text(doc, &text, kind, now);
                }
            }
            egui::Event::Ime(ime_event) => match ime_event {
                egui::ImeEvent::Preedit { text, .. } => {
                    state.ime_preedit = (!text.is_empty()).then(|| Zeroizing::new(text));
                    state.last_interaction_time = now;
                }
                egui::ImeEvent::Commit(text) => {
                    state.ime_preedit = None;
                    if !text.is_empty() && text != "\n" && text != "\r" {
                        changed |= state.insert_text(doc, &text, EditKind::Other, now);
                    }
                }
                _ => {
                    state.ime_preedit = None;
                }
            },
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let by_word = word_modifier(modifiers);
                let no_ctrl_alt = !modifiers.command && !modifiers.ctrl && !modifiers.alt;

                match key {
                    egui::Key::Enter if no_ctrl_alt => {
                        state.ime_preedit = None;
                        changed |= state.insert_text(doc, "\n", EditKind::Other, now);
                    }
                    egui::Key::Tab if no_ctrl_alt => {
                        state.ime_preedit = None;
                        if modifiers.shift {
                            changed |= state.decrease_indentation(doc, now);
                        } else {
                            changed |= state.insert_text(doc, "\t", EditKind::Other, now);
                        }
                    }
                    egui::Key::Backspace if !modifiers.alt || (cfg!(target_os = "macos") && !modifiers.command) => {
                        state.ime_preedit = None;
                        changed |= state.backspace(doc, by_word, now);
                    }
                    egui::Key::Delete if !modifiers.alt || (cfg!(target_os = "macos") && !modifiers.command) => {
                        state.ime_preedit = None;
                        changed |= state.delete_forward(doc, by_word, now);
                    }
                    egui::Key::A if modifiers.command && !modifiers.alt && !modifiers.shift => {
                        state.select_all(doc);
                        state.last_interaction_time = now;
                    }
                    egui::Key::Z if modifiers.command && !modifiers.alt && !modifiers.shift => {
                        state.ime_preedit = None;
                        changed |= state.undo(doc, now);
                    }
                    egui::Key::Z if modifiers.command && !modifiers.alt && modifiers.shift => {
                        state.ime_preedit = None;
                        changed |= state.redo(doc, now);
                    }
                    egui::Key::Y if modifiers.command && !modifiers.alt && !modifiers.shift => {
                        state.ime_preedit = None;
                        changed |= state.redo(doc, now);
                    }
                    egui::Key::ArrowLeft
                        if !modifiers.alt || (cfg!(target_os = "macos") && !modifiers.command) =>
                    {
                        if cfg!(target_os = "macos") && modifiers.command {
                            state.move_line_start(modifiers.shift);
                        } else {
                            state.move_left(doc, modifiers.shift, by_word);
                        }
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    egui::Key::ArrowRight
                        if !modifiers.alt || (cfg!(target_os = "macos") && !modifiers.command) =>
                    {
                        if cfg!(target_os = "macos") && modifiers.command {
                            state.move_line_end(doc, modifiers.shift);
                        } else {
                            state.move_right(doc, modifiers.shift, by_word);
                        }
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    egui::Key::ArrowUp if !modifiers.alt && !modifiers.command && !modifiers.ctrl => {
                        let start_pos = if !modifiers.shift {
                            if let Some(range) = state.selection() {
                                state.anchor = None;
                                state.preferred_x = None;
                                state.prefer_next_row = true;
                                range.start
                            } else {
                                state.cursor
                            }
                        } else {
                            state.cursor
                        };
                        let mut pref = state.preferred_x;
                        let (target, prefer_next_row) = state.layout_cache.move_vertical(
                            ui,
                            doc,
                            VisualCursor::new(start_pos, state.prefer_next_row),
                            -1,
                            &mut pref,
                            ctx_info.row_height,
                        );
                        state.preferred_x = pref;
                        state.move_to(target, prefer_next_row, modifiers.shift);
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    egui::Key::ArrowDown
                        if !modifiers.alt && !modifiers.command && !modifiers.ctrl =>
                    {
                        let start_pos = if !modifiers.shift {
                            if let Some(range) = state.selection() {
                                state.anchor = None;
                                state.preferred_x = None;
                                state.prefer_next_row = false;
                                range.end
                            } else {
                                state.cursor
                            }
                        } else {
                            state.cursor
                        };
                        let mut pref = state.preferred_x;
                        let (target, prefer_next_row) = state.layout_cache.move_vertical(
                            ui,
                            doc,
                            VisualCursor::new(start_pos, state.prefer_next_row),
                            1,
                            &mut pref,
                            ctx_info.row_height,
                        );
                        state.preferred_x = pref;
                        state.move_to(target, prefer_next_row, modifiers.shift);
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    egui::Key::PageUp
                        if !modifiers.alt && !modifiers.command && !modifiers.ctrl =>
                    {
                        let mut pref = state.preferred_x;
                        let (target, prefer_next_row) = state.layout_cache.move_vertical(
                            ui,
                            doc,
                            VisualCursor::new(state.cursor, state.prefer_next_row),
                            -ctx_info.page_rows,
                            &mut pref,
                            ctx_info.row_height,
                        );
                        state.preferred_x = pref;
                        state.move_to(target, prefer_next_row, modifiers.shift);
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    egui::Key::PageDown
                        if !modifiers.alt && !modifiers.command && !modifiers.ctrl =>
                    {
                        let mut pref = state.preferred_x;
                        let (target, prefer_next_row) = state.layout_cache.move_vertical(
                            ui,
                            doc,
                            VisualCursor::new(state.cursor, state.prefer_next_row),
                            ctx_info.page_rows,
                            &mut pref,
                            ctx_info.row_height,
                        );
                        state.preferred_x = pref;
                        state.move_to(target, prefer_next_row, modifiers.shift);
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    egui::Key::Home if !modifiers.alt => {
                        if modifiers.command || modifiers.ctrl {
                            state.move_doc_start(modifiers.shift);
                        } else if state.layout_cache.word_wrap() {
                            let (pos, prefer_next) = state.layout_cache.visual_line_start(
                                ui,
                                doc,
                                state.cursor,
                                state.prefer_next_row,
                                ctx_info.row_height,
                            );
                            state.preferred_x = None;
                            state.move_to(pos, prefer_next, modifiers.shift);
                        } else {
                            state.move_line_start(modifiers.shift);
                        }
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    egui::Key::End if !modifiers.alt => {
                        if modifiers.command || modifiers.ctrl {
                            state.move_doc_end(doc, modifiers.shift);
                        } else if state.layout_cache.word_wrap() {
                            let (pos, prefer_next) = state.layout_cache.visual_line_end(
                                ui,
                                doc,
                                state.cursor,
                                state.prefer_next_row,
                                ctx_info.row_height,
                            );
                            state.preferred_x = None;
                            state.move_to(pos, prefer_next, modifiers.shift);
                        } else {
                            state.move_line_end(doc, modifiers.shift);
                        }
                        state.request_scroll_to_cursor();
                        state.last_interaction_time = now;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    changed
}

fn word_modifier(modifiers: egui::Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.alt
    } else {
        modifiers.ctrl || modifiers.command
    }
}
