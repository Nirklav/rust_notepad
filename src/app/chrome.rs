use std::time::Instant;

use eframe::egui;

use crate::state::tab_content::TabContent;
use crate::ui::theme::{self, Palette};
use crate::windows::{backup_window::BackupWindow, new_file_window::NewFileWindow};

use super::{DEFAULT_FONT_SIZE, ModalWindow, NotepadApp};

impl NotepadApp {
    pub(super) fn show_menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let palette = Palette::for_visuals(ui.visuals());

        egui::Panel::top("menu_bar")
            .frame(
                egui::Frame::NONE
                    .fill(palette.chrome_bg)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .stroke(egui::Stroke::new(1.0, palette.border_subtle)),
            )
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button("File", |ui| {
                        let editing_blocked = self.editing_blocked();
                        if ui
                            .add_enabled(
                                !editing_blocked,
                                egui::Button::new("New note").shortcut_text("Ctrl+N"),
                            )
                            .clicked()
                        {
                            self.modal = Some(ModalWindow::NewFile(NewFileWindow::new()));
                            ui.close();
                        }

                        if ui
                            .add_enabled(
                                !editing_blocked,
                                egui::Button::new("Save all").shortcut_text("Ctrl+S"),
                            )
                            .clicked()
                        {
                            self.request_save(&ctx);
                            ui.close();
                        }

                        if ui
                            .add_enabled(
                                !self.is_exiting(),
                                egui::Button::new("Backups…"),
                            )
                            .clicked()
                        {
                            self.modal =
                                Some(ModalWindow::Backup(BackupWindow::new(&self.state.config)));
                            ui.close();
                        }

                        ui.separator();

                        if ui
                            .add_enabled(!self.is_exiting(), egui::Button::new("Exit"))
                            .clicked()
                        {
                            self.request_exit(&ctx);
                            ui.close();
                        }
                    });

                    ui.menu_button("View", |ui| {
                        let mut word_wrap = self.state.config.word_wrap;
                        if ui.checkbox(&mut word_wrap, "Word wrap").clicked() {
                            self.set_word_wrap(word_wrap);
                            ui.close();
                        }
                        let mut dark_mode = ui.visuals().dark_mode;
                        if ui.checkbox(&mut dark_mode, "Dark mode").clicked() {
                            self.set_dark_mode(&ctx, dark_mode);
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add(egui::Button::new("Zoom in").shortcut_text("Ctrl++"))
                            .clicked()
                        {
                            self.set_font_size(self.state.config.font_size + 1.0);
                            ui.close();
                        }
                        if ui
                            .add(egui::Button::new("Zoom out").shortcut_text("Ctrl+-"))
                            .clicked()
                        {
                            self.set_font_size(self.state.config.font_size - 1.0);
                            ui.close();
                        }
                        if ui
                            .add(egui::Button::new("Reset zoom").shortcut_text("Ctrl+0"))
                            .clicked()
                        {
                            self.set_font_size(DEFAULT_FONT_SIZE);
                            ui.close();
                        }
                    });

                    if ui
                        .add_enabled(
                            !self.is_exiting(),
                            egui::Button::new("About").frame(false),
                        )
                        .clicked()
                    {
                        self.modal = Some(ModalWindow::About);
                    }
                });
            });
    }

    pub(super) fn show_tabs_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let keys = self.state.tabs.keys();
        let editing_blocked = self.editing_blocked();
        let tabs_busy = self.tabs_busy();
        let tabs_exclusive = self.tabs_exclusive();
        let palette = Palette::for_visuals(ui.visuals());

        let mut tab_to_remove: Option<u64> = None;
        let mut tab_to_lock: Option<u64> = None;
        let mut open_new_file = false;

        egui::Panel::top("tabs_bar")
            .frame(
                egui::Frame::NONE
                    .fill(palette.chrome_bg)
                    .inner_margin(egui::Margin {
                        left: 8,
                        right: 8,
                        top: 6,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                let panel_rect = ui.max_rect();
                egui::ScrollArea::horizontal()
                    .id_salt("tabs_scroll")
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for key in keys {
                                let Some(tab) = self.state.tabs.try_get(key) else {
                                    continue;
                                };
                                let tab_name = tab.name.clone();
                                let tab_busy = self.is_tab_busy(key);
                                let can_remove = !editing_blocked && !tabs_busy && !tab_busy;
                                let can_lock = !editing_blocked && !tabs_exclusive && !tab_busy;
                                let lock_state = match &tab.content {
                                    TabContent::Clear { .. } => None,
                                    TabContent::Opened { .. } => Some(false),
                                    TabContent::Closed { .. } => Some(true),
                                };
                                let selected = self.active_tab == Some(key);

                                let tab_id = ui.make_persistent_id(("tab_item", key));
                                let hovered = ui.rect_contains_pointer(
                                    ui.ctx()
                                        .data(|d| d.get_temp::<egui::Rect>(tab_id))
                                        .unwrap_or(egui::Rect::NOTHING),
                                );
                                let fill = if selected {
                                    palette.editor_bg
                                } else if hovered {
                                    palette.tab_inactive_hover
                                } else {
                                    palette.tab_inactive_bg
                                };

                                let stroke = if selected {
                                    egui::Stroke::new(1.0, palette.border)
                                } else {
                                    egui::Stroke::new(1.0, palette.border_subtle)
                                };

                                let frame_resp = egui::Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(egui::CornerRadius {
                                        nw: 6,
                                        ne: 6,
                                        sw: 0,
                                        se: 0,
                                    })
                                    .inner_margin(egui::Margin {
                                        left: 10,
                                        right: 6,
                                        top: 6,
                                        bottom: 6,
                                    })
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            if let Some(locked) = lock_state {
                                                let lock_color = if locked {
                                                    palette.lock_closed
                                                } else {
                                                    palette.lock_open
                                                };
                                                theme::draw_lock_icon(ui, locked, 12.0, lock_color);
                                            }

                                            let label_text = if selected {
                                                egui::RichText::new(&tab_name)
                                                    .color(palette.text_primary)
                                                    .strong()
                                            } else {
                                                egui::RichText::new(&tab_name)
                                                    .color(palette.text_muted)
                                            };

                                            let label_resp = ui.add_enabled(
                                                !editing_blocked,
                                                egui::Button::new(label_text)
                                                    .frame(false)
                                                    .min_size(egui::vec2(0.0, 18.0)),
                                            );
                                            if label_resp.clicked() {
                                                self.active_tab = Some(key);
                                            }

                                            let close_resp = ui
                                                .add_enabled(
                                                    can_remove,
                                                    egui::Button::new(
                                                        egui::RichText::new("×")
                                                            .color(palette.text_muted),
                                                    )
                                                    .frame(false)
                                                    .min_size(egui::vec2(16.0, 18.0)),
                                                )
                                                .on_hover_text("Delete note");
                                            if close_resp.clicked() {
                                                tab_to_remove = Some(key);
                                            }
                                        });
                                    })
                                    .response;

                                ui.ctx().data_mut(|d| d.insert_temp(tab_id, frame_resp.rect));

                                let tab_interact = frame_resp.interact(egui::Sense::click());
                                if !editing_blocked && tab_interact.clicked() {
                                    self.active_tab = Some(key);
                                }

                                if !editing_blocked {
                                    tab_interact.context_menu(|ui| {
                                        if lock_state == Some(false)
                                            && ui
                                                .add_enabled(
                                                    can_lock,
                                                    egui::Button::new("Lock note"),
                                                )
                                                .clicked()
                                        {
                                            tab_to_lock = Some(key);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                can_remove,
                                                egui::Button::new("Delete note"),
                                            )
                                            .clicked()
                                        {
                                            tab_to_remove = Some(key);
                                            ui.close();
                                        }
                                    });
                                }

                                let rect = frame_resp.rect;
                                if selected {
                                    // Top accent strip on the active tab.
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(rect.left() + 4.0, rect.top() + 1.0),
                                            egui::pos2(rect.right() - 4.0, rect.top() + 1.0),
                                        ],
                                        egui::Stroke::new(2.0, palette.accent),
                                    );
                                    // Cover the bottom border so the active tab merges into the editor.
                                    ui.painter().line_segment(
                                        [
                                            egui::pos2(rect.left() + 1.0, rect.bottom()),
                                            egui::pos2(rect.right() - 1.0, rect.bottom()),
                                        ],
                                        egui::Stroke::new(2.0, palette.editor_bg),
                                    );
                                }
                            }

                            ui.add_space(2.0);
                            if ui
                                .add_enabled(
                                    !editing_blocked,
                                    egui::Button::new(
                                        egui::RichText::new("+")
                                            .size(15.0)
                                            .color(palette.text_muted),
                                    )
                                    .frame(false)
                                    .min_size(egui::vec2(26.0, 26.0)),
                                )
                                .on_hover_text("New note (Ctrl+N)")
                                .clicked()
                            {
                                open_new_file = true;
                            }
                        });
                    });

                // Subtle bottom divider across the full tab strip width.
                ui.painter().line_segment(
                    [
                        egui::pos2(panel_rect.left(), panel_rect.bottom()),
                        egui::pos2(panel_rect.right(), panel_rect.bottom()),
                    ],
                    egui::Stroke::new(1.0, palette.border_subtle),
                );
            });

        if let Some(key) = tab_to_lock {
            self.request_lock_tab(&ctx, key);
        }
        if let Some(key) = tab_to_remove {
            self.confirm_remove_tab(key);
        }
        if open_new_file {
            self.modal = Some(ModalWindow::NewFile(NewFileWindow::new()));
        }
    }

    pub(super) fn show_status_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let palette = Palette::for_visuals(ui.visuals());
        let now = Instant::now();
        if self
            .status_notice
            .as_ref()
            .is_some_and(|(_, expires)| now >= *expires)
        {
            self.status_notice = None;
        }
        if let Some((_, expires)) = &self.status_notice {
            ui.ctx()
                .request_repaint_after(expires.saturating_duration_since(now));
        }

        let mut lock_active = false;
        let tabs_exclusive = self.tabs_exclusive();
        let active_meta = self.active_tab.and_then(|key| {
            let tab = self.state.tabs.try_get(key)?;
            let can_lock_tab = !tabs_exclusive && !self.is_tab_busy(key);
            Some(match &tab.content {
                TabContent::Clear { text } => (
                    key,
                    "Plain text",
                    None,
                    Some((text.line_count(), text.char_count())),
                ),
                TabContent::Opened { text, .. } => (
                    key,
                    "Encrypted (Unlocked)",
                    Some(can_lock_tab),
                    Some((text.line_count(), text.char_count())),
                ),
                TabContent::Closed { .. } => (key, "Encrypted (Locked)", None, None),
            })
        });

        let editing_blocked = self.editing_blocked();
        let statuses = self.tasks.statuses();

        egui::Panel::bottom("status_bar")
            .frame(
                egui::Frame::NONE
                    .fill(palette.chrome_bg)
                    .inner_margin(egui::Margin::symmetric(12, 5))
                    .stroke(egui::Stroke::new(1.0, palette.border_subtle)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if !statuses.is_empty() {
                        ui.spinner();
                        let text = statuses
                            .iter()
                            .map(|status| {
                                if status.queued {
                                    format!("{} (queued)", status.label)
                                } else {
                                    status.label.to_owned()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(" · ");
                        ui.label(
                            egui::RichText::new(text)
                                .small()
                                .color(palette.text_muted),
                        );
                    } else if let Some((notice, _)) = &self.status_notice {
                        ui.label(
                            egui::RichText::new(notice)
                                .small()
                                .color(palette.lock_open),
                        );
                    } else {
                        ui.label(
                            egui::RichText::new("Ready")
                                .small()
                                .color(palette.text_muted),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut toggle_wrap = false;
                        let wrap_label = if self.state.config.word_wrap {
                            "Wrap: On"
                        } else {
                            "Wrap: Off"
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(wrap_label)
                                        .small()
                                        .color(palette.text_muted),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            toggle_wrap = true;
                        }
                        if toggle_wrap {
                            self.set_word_wrap(!self.state.config.word_wrap);
                        }

                        if let Some((_, kind_label, lock_enabled, counts)) = active_meta {
                            ui.label(
                                egui::RichText::new("·")
                                    .small()
                                    .color(palette.text_muted),
                            );
                            if let Some((lines, chars)) = counts {
                                ui.label(
                                    egui::RichText::new(format!("{lines} lines, {chars} chars"))
                                        .small()
                                        .color(palette.text_muted),
                                );
                                ui.label(
                                    egui::RichText::new("·")
                                        .small()
                                        .color(palette.text_muted),
                                );
                            }
                            ui.label(
                                egui::RichText::new(kind_label)
                                    .small()
                                    .color(palette.text_muted),
                            );
                            if let Some(can_lock) = lock_enabled {
                                ui.label(
                                    egui::RichText::new("·")
                                        .small()
                                        .color(palette.text_muted),
                                );
                                if ui
                                    .add_enabled(
                                        !editing_blocked && can_lock,
                                        egui::Button::new(
                                            egui::RichText::new("Lock")
                                                .small()
                                                .color(palette.accent),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("Save and lock this note")
                                    .clicked()
                                {
                                    lock_active = true;
                                }
                            }
                        }
                    });
                });
            });

        if lock_active {
            if let Some((key, _, _, _)) = active_meta {
                self.request_lock_tab(&ctx, key);
            }
        }
    }
}
