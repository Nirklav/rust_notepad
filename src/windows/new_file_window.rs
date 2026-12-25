use eframe::egui;

use crate::state::{self, app_state::AppState};
use crate::ui::{
    password_text::{self, PasswordText},
    theme::{self, Palette},
};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum NewFileTab {
    #[default]
    Clear,
    Protected,
}

#[derive(Default)]
pub struct NewFileWindow {
    pub open: bool,
    pub tab: NewFileTab,
    open_seq: u64,
    focus_name: bool,
    focus_password: bool,
    focus_confirm: bool,
    confirm_password: PasswordText,
    error: Option<String>,
}

pub enum NewFileAction {
    None,
    CreateClear,
    CreateProtected,
}

impl NewFileWindow {
    pub fn open(&mut self) {
        self.open = true;
        self.open_seq = self.open_seq.wrapping_add(1);
        self.focus_name = true;
        self.focus_password = false;
        self.focus_confirm = false;
        self.confirm_password.clear();
        self.error = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn close(&mut self, state: &mut AppState) {
        self.open = false;
        self.confirm_password.clear();
        self.error = None;
        state.new_tab.name.clear();
        state.new_tab.password.clear();
    }

    fn validate(&self, state: &AppState) -> Result<(), String> {
        let name = state.new_tab.name.trim();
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
            if state.new_tab.password.value().is_empty() {
                return Err("Enter a password.".to_owned());
            }
            if state.new_tab.password.value() != self.confirm_password.value() {
                return Err("Passwords do not match.".to_owned());
            }
        }
        Ok(())
    }

    pub fn show(&mut self, ctx: &egui::Context, state: &mut AppState) -> NewFileAction {
        if !self.open {
            return NewFileAction::None;
        }

        let mut action = NewFileAction::None;
        let mut canceled = false;
        let disabled = state.editing_blocked || state.tabs.disk_busy();
        let seq = self.open_seq;

        let modal_resp = egui::Modal::new(egui::Id::unique("new_file_modal")).show(ctx, |ui| {
            let palette = Palette::for_visuals(ui.visuals());
            ui.set_width(370.0);

            ui.heading("New note");
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                let prev_tab = self.tab;
                ui.selectable_value(&mut self.tab, NewFileTab::Clear, "Plain text");
                ui.selectable_value(&mut self.tab, NewFileTab::Protected, "Protected");
                if self.tab != prev_tab {
                    self.error = None;
                    if self.tab == NewFileTab::Clear {
                        self.confirm_password.clear();
                    }
                }
            });
            ui.separator();
            ui.add_space(6.0);

            let mut submitted = false;
            egui::Grid::new("new_file_grid")
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Name:");
                    let name_resp = ui.add(
                        egui::TextEdit::singleline(&mut state.new_tab.name)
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
                            egui::TextEdit::singleline(&mut state.new_tab.password)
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
                        if pass_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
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

            if let Some(err) = &self.error {
                ui.add_space(6.0);
                ui.colored_label(palette.danger, err);
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let create_clicked = theme::primary_button(
                        ui,
                        !disabled,
                        "Create",
                        egui::vec2(84.0, 28.0),
                    )
                    .clicked();
                    ui.add_space(4.0);
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(76.0, 28.0)))
                        .clicked()
                    {
                        canceled = true;
                    }

                    if !disabled && (create_clicked || submitted) {
                        match self.validate(state) {
                            Ok(()) => {
                                state.new_tab.name = state.new_tab.name.trim().to_owned();
                                action = match self.tab {
                                    NewFileTab::Clear => NewFileAction::CreateClear,
                                    NewFileTab::Protected => NewFileAction::CreateProtected,
                                };
                            }
                            Err(err) => self.error = Some(err),
                        }
                    }
                });
            });
        });

        if modal_resp.should_close() || canceled {
            self.close(state);
        }

        action
    }
}
