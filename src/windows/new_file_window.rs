use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui;
use zeroize::Zeroizing;

use crate::state::{self, app_state::AppState};
use crate::ui::{
    password_text::{self, PasswordText},
    theme::{self, Palette},
};

static NEXT_OPEN_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum NewFileTab {
    #[default]
    Clear,
    Protected,
}

pub struct NewFileWindow {
    tab: NewFileTab,
    open_seq: u64,
    creating: bool,
    focus_name: bool,
    focus_password: bool,
    focus_confirm: bool,
    name: String,
    password: PasswordText,
    confirm_password: PasswordText,
    error: Option<String>,
}

pub enum NewFileAction {
    None,
    Create {
        name: String,
        password: Option<Zeroizing<String>>,
    },
    Close,
}

impl NewFileWindow {
    pub fn new() -> Self {
        Self {
            tab: NewFileTab::Clear,
            open_seq: NEXT_OPEN_SEQ.fetch_add(1, Ordering::Relaxed),
            creating: false,
            focus_name: true,
            focus_password: false,
            focus_confirm: false,
            name: String::new(),
            password: PasswordText::new(),
            confirm_password: PasswordText::new(),
            error: None,
        }
    }

    pub fn open_seq(&self) -> u64 {
        self.open_seq
    }

    pub fn set_creating(&mut self, creating: bool) {
        self.creating = creating;
        if creating {
            self.error = None;
        }
    }

    pub fn set_error(&mut self, error: String) {
        self.creating = false;
        self.error = Some(error);
    }

    fn validate(&self, state: &AppState) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Enter a note name.".to_owned());
        }
        let filename = format!("{name}.txt");
        if !state::is_note_filename(&filename) {
            return Err("This name contains characters not allowed in a file name.".to_owned());
        }
        if state.tabs.has_name(name) {
            return Err(format!("A note named \"{name}\" already exists."));
        }
        if self.tab == NewFileTab::Protected {
            if self.password.value().is_empty() {
                return Err("Enter a password.".to_owned());
            }
            if self.password.value() != self.confirm_password.value() {
                return Err("Passwords do not match.".to_owned());
            }
        }
        Ok(())
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        state: &AppState,
        disabled: bool,
        covered: bool,
    ) -> NewFileAction {
        let mut action = NewFileAction::None;
        let mut canceled = false;
        let seq = self.open_seq;

        let creating = self.creating;
        let submit_disabled = disabled || creating;
        let modal_resp = egui::Modal::new(egui::Id::unique("new_file_modal")).show(ctx, |ui| {
            if covered {
                ui.disable();
            }
            let palette = Palette::for_visuals(ui.visuals());
            ui.set_width(370.0);

            ui.heading("New note");
            ui.add_space(6.0);

            let mut submitted = false;
            ui.add_enabled_ui(!creating, |ui| {
                ui.horizontal(|ui| {
                    let prev_tab = self.tab;
                    ui.selectable_value(&mut self.tab, NewFileTab::Clear, "Plain text");
                    ui.selectable_value(&mut self.tab, NewFileTab::Protected, "Protected");
                    if self.tab != prev_tab {
                        self.error = None;
                        if self.tab == NewFileTab::Clear {
                            self.password.clear();
                            self.confirm_password.clear();
                        }
                    }
                });
                ui.separator();
                ui.add_space(6.0);

                egui::Grid::new("new_file_grid")
                    .num_columns(2)
                    .spacing([10.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Name:");
                        let name_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.name)
                                .id_salt(("new_file_name", seq))
                                .hint_text("My note")
                                .desired_width(250.0),
                        );
                        if name_resp.changed() {
                            self.error = None;
                        }
                        if self.focus_name {
                            name_resp.request_focus();
                            self.focus_name = false;
                        }
                        if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            match self.tab {
                                NewFileTab::Clear => submitted = true,
                                NewFileTab::Protected => self.focus_password = true,
                            }
                        }
                        ui.end_row();

                        if self.tab == NewFileTab::Protected {
                            ui.label("Password:");
                            let pass_resp = ui.add(
                                egui::TextEdit::singleline(&mut self.password)
                                    .id_salt(("new_file_password", seq))
                                    .password(true)
                                    .hint_text("Enter password")
                                    .desired_width(250.0),
                            );
                            password_text::clear_edit_undoer(ctx, pass_resp.id);
                            if pass_resp.changed() {
                                self.error = None;
                            }
                            if self.focus_password {
                                pass_resp.request_focus();
                                self.focus_password = false;
                            }
                            if pass_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                self.focus_confirm = true;
                            }
                            ui.end_row();

                            ui.label("Confirm:");
                            let confirm_resp = ui.add(
                                egui::TextEdit::singleline(&mut self.confirm_password)
                                    .id_salt(("new_file_confirm_password", seq))
                                    .password(true)
                                    .hint_text("Repeat password")
                                    .desired_width(250.0),
                            );
                            password_text::clear_edit_undoer(ctx, confirm_resp.id);
                            if confirm_resp.changed() {
                                self.error = None;
                            }
                            if self.focus_confirm {
                                confirm_resp.request_focus();
                                self.focus_confirm = false;
                            }
                            if confirm_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                submitted = true;
                            }
                            ui.end_row();
                        }
                    });
            });

            if creating {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        egui::RichText::new("Creating note…")
                            .small()
                            .color(palette.text_muted),
                    );
                });
            } else if let Some(err) = &self.error {
                ui.add_space(6.0);
                ui.colored_label(palette.danger, err);
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let create_clicked = theme::primary_button(
                        ui,
                        !submit_disabled,
                        "Create",
                        egui::vec2(84.0, 28.0),
                    )
                    .clicked();
                    ui.add_space(4.0);
                    if ui
                        .add_enabled(
                            !creating,
                            egui::Button::new("Cancel").min_size(egui::vec2(76.0, 28.0)),
                        )
                        .clicked()
                    {
                        canceled = true;
                    }

                    if !covered && !submit_disabled && (create_clicked || submitted) {
                        match self.validate(state) {
                            Ok(()) => {
                                let name = self.name.trim().to_owned();
                                let password = match self.tab {
                                    NewFileTab::Clear => None,
                                    NewFileTab::Protected => {
                                        Some(Zeroizing::new(self.password.value().to_owned()))
                                    }
                                };
                                action = NewFileAction::Create { name, password };
                            }
                            Err(err) => self.error = Some(err),
                        }
                    }
                });
            });
        });

        if !covered && !creating && (modal_resp.should_close() || canceled) {
            return NewFileAction::Close;
        }

        action
    }
}
