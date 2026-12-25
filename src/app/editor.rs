use eframe::egui;

use crate::state::tab_content::TabContent;
use crate::ui::{
    password_text,
    theme::{self, Palette},
};
use crate::windows::new_file_window::NewFileWindow;

use super::{ModalWindow, NotepadApp};

fn last_focused_closed_tab_id() -> egui::Id {
    egui::Id::unique("last_focused_closed_tab")
}

pub(super) fn clear_last_focused_closed_tab(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<u64>(last_focused_closed_tab_id()));
}

impl NotepadApp {
    pub(super) fn show_editor(&mut self, ui: &mut egui::Ui) {
        let editing_blocked = self.state.editing_blocked;
        let operation_busy = !self.state.operation_status.is_empty();
        let active_tab = self.active_tab;
        let can_autofocus_password = !editing_blocked && !self.has_modal();
        let palette = Palette::for_visuals(ui.visuals());
        let font_size = self.state.config.font_size;
        let word_wrap = self.state.config.word_wrap;
        let ctx = ui.ctx().clone();
        let mut open_new_file = false;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette.editor_bg))
            .show(ui, |ui| {
                ui.add_enabled_ui(!editing_blocked, |ui| {
                    let Some(key) = active_tab else {
                        let available = ui.available_rect_before_wrap();
                        let box_rect = egui::Rect::from_center_size(
                            available.center(),
                            egui::vec2(300.0, 120.0),
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(box_rect), |ui| {
                            ui.vertical_centered(|ui| {
                                ui.heading("No open notes");
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Create a plain or password-protected note to get started.",
                                    )
                                    .color(palette.text_muted),
                                );
                                ui.add_space(12.0);
                                if theme::primary_button(
                                    ui,
                                    !editing_blocked,
                                    "New note",
                                    egui::vec2(120.0, 32.0),
                                )
                                .clicked()
                                {
                                    open_new_file = true;
                                }
                            });
                        });
                        return;
                    };

                    let Some(tab) = self.state.tabs.try_get_mut(key) else {
                        return;
                    };
                    let tab_name = tab.name.clone();
                    let mut should_unlock = false;

                    match &mut tab.content {
                        TabContent::Clear { text } | TabContent::Opened { text, .. } => {
                            if ctx.data(|d| d.get_temp::<u64>(last_focused_closed_tab_id()))
                                == Some(key)
                            {
                                clear_last_focused_closed_tab(&ctx);
                            }

                            egui::Frame::NONE
                                .inner_margin(egui::Margin::symmetric(14, 12))
                                .show(ui, |ui| {
                                    let available = ui.available_size();
                                    let scroll = if word_wrap {
                                        egui::ScrollArea::vertical()
                                    } else {
                                        egui::ScrollArea::both()
                                    };
                                    scroll
                                        .id_salt(("note_scroll", key))
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            let mut layouter = |ui: &egui::Ui,
                                                                buf: &dyn egui::TextBuffer,
                                                                wrap_width: f32| {
                                                let max_width = if word_wrap {
                                                    wrap_width
                                                } else {
                                                    f32::INFINITY
                                                };
                                                let mut job = egui::text::LayoutJob::simple(
                                                    buf.as_str().to_owned(),
                                                    egui::FontId::monospace(font_size),
                                                    palette.text_primary,
                                                    max_width,
                                                );
                                                job.wrap.max_width = max_width;
                                                job.keep_trailing_whitespace = true;
                                                ui.painter().layout_job(job)
                                            };

                                            let response = ui.add(
                                                egui::TextEdit::multiline(text)
                                                    .id_salt(("note_editor", key))
                                                    .font(egui::FontId::monospace(font_size))
                                                    .min_size(available)
                                                    .desired_width(if word_wrap {
                                                        available.x
                                                    } else {
                                                        f32::INFINITY
                                                    })
                                                    .interactive(!editing_blocked)
                                                    .lock_focus(true)
                                                    .frame(egui::Frame::NONE)
                                                    .layouter(&mut layouter),
                                            );

                                            if editing_blocked && response.has_focus() {
                                                ui.memory_mut(|m| m.surrender_focus(response.id));
                                            }

                                            if !editing_blocked {
                                                let editor_id = response.id;
                                                response.context_menu(|ui| {
                                                    if ui.button("Cut").clicked() {
                                                        ui.memory_mut(|m| {
                                                            m.request_focus(editor_id)
                                                        });
                                                        ctx.send_viewport_cmd(
                                                            egui::ViewportCommand::RequestCut,
                                                        );
                                                        ui.close();
                                                    }
                                                    if ui.button("Copy").clicked() {
                                                        ui.memory_mut(|m| {
                                                            m.request_focus(editor_id)
                                                        });
                                                        ctx.send_viewport_cmd(
                                                            egui::ViewportCommand::RequestCopy,
                                                        );
                                                        ui.close();
                                                    }
                                                    if ui.button("Paste").clicked() {
                                                        ui.memory_mut(|m| {
                                                            m.request_focus(editor_id)
                                                        });
                                                        ctx.send_viewport_cmd(
                                                            egui::ViewportCommand::RequestPaste,
                                                        );
                                                        ui.close();
                                                    }
                                                });
                                            }
                                        });
                                });
                        }
                        TabContent::Closed { password, error } => {
                            let available_rect = ui.available_rect_before_wrap();
                            let card_width = 340.0_f32.min(available_rect.width() - 32.0);
                            let card_height = if error.is_some() { 210.0 } else { 184.0 };
                            let center_rect = egui::Rect::from_center_size(
                                available_rect.center(),
                                egui::vec2(card_width, card_height),
                            );

                            ui.scope_builder(egui::UiBuilder::new().max_rect(center_rect), |ui| {
                                egui::Frame::new()
                                    .fill(palette.card_bg)
                                    .stroke(egui::Stroke::new(1.0, palette.border))
                                    .corner_radius(egui::CornerRadius::same(10))
                                    .inner_margin(egui::Margin::same(22))
                                    .show(ui, |ui| {
                                        ui.set_width(card_width - 44.0);
                                        ui.horizontal(|ui| {
                                            theme::draw_lock_icon(
                                                ui,
                                                true,
                                                18.0,
                                                palette.lock_closed,
                                            );
                                            ui.heading(&tab_name);
                                        });
                                        ui.add_space(4.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "This note is encrypted. Enter its password to unlock.",
                                            )
                                            .small()
                                            .color(palette.text_muted),
                                        );
                                        ui.add_space(14.0);

                                        let response = ui.add(
                                            egui::TextEdit::singleline(password)
                                                .id_salt(("note_password", key))
                                                .password(true)
                                                .hint_text("Enter password")
                                                .interactive(!editing_blocked)
                                                .desired_width(f32::INFINITY),
                                        );
                                        password_text::clear_edit_undoer(&ctx, response.id);

                                        if response.changed() {
                                            *error = None;
                                        }

                                        let last_focused = ctx.data(|d| {
                                            d.get_temp::<u64>(last_focused_closed_tab_id())
                                        });
                                        if editing_blocked && response.has_focus() {
                                            ui.memory_mut(|m| m.surrender_focus(response.id));
                                        } else if can_autofocus_password
                                            && last_focused != Some(key)
                                        {
                                            response.request_focus();
                                            ctx.data_mut(|d| {
                                                d.insert_temp(last_focused_closed_tab_id(), key)
                                            });
                                        }

                                        if let Some(err_msg) = error.as_deref() {
                                            ui.add_space(6.0);
                                            ui.label(
                                                egui::RichText::new(err_msg)
                                                    .small()
                                                    .color(palette.danger),
                                            );
                                        }

                                        ui.add_space(12.0);
                                        let enter = response.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        let clicked = theme::primary_button(
                                            ui,
                                            !editing_blocked && !operation_busy,
                                            "Unlock",
                                            egui::vec2(ui.available_width(), 32.0),
                                        )
                                        .clicked();

                                        if !editing_blocked && !operation_busy && (enter || clicked) {
                                            should_unlock = true;
                                        }
                                    });
                            });
                        }
                    }

                    if should_unlock {
                        self.start_unlock(&ctx, key);
                    }
                });
            });

        if open_new_file {
            self.modal = Some(ModalWindow::NewFile(NewFileWindow::new()));
        }
    }
}
