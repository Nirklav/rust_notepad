use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::backups::{Backup, BackupArchive, PreparedRestore};
use crate::error::AppError;
use crate::ipc::ipc_command::WindowActivation;
use crate::state::{
    self,
    app_state::AppState,
    config::Config,
    tab::Tab,
    tab_content::TabContent,
    tabs::{SavedNotes, Tabs},
};
use crate::ui::{
    password_text,
    theme::{self, Palette},
};
use crate::windows::{
    about_window,
    backup_window::{BackupAction, BackupWindow},
    dialogs::{self, ConfirmDialog, ConfirmKind, ConfirmResponse, InfoDialog},
    new_file_window::{NewFileAction, NewFileWindow},
};

const DEFAULT_FONT_SIZE: f32 = 14.0;
const MIN_FONT_SIZE: f32 = 11.0;
const MAX_FONT_SIZE: f32 = 28.0;
const NOTICE_DURATION: Duration = Duration::from_secs(3);

enum Outcome {
    Saved(SavedNotes, Option<(Config, Result<BackupArchive, AppError>)>),
    SaveFailed(SavedNotes, AppError),
    Uploaded(Result<(), AppError>, Config),
    Staged(Result<PreparedRestore, AppError>),
    Published(SavedNotes, Result<Vec<Tab>, AppError>),
    Discarded,
    Unlocked(u64, Result<Tab, AppError>),
    Locked(u64, Result<Tab, AppError>),
}

impl Outcome {
    fn save_failed(error: AppError) -> Self {
        Self::SaveFailed(SavedNotes::default(), error)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Waiting,
    Saving,
    Confirming { save_failed: bool },
    Approved,
}

pub struct NotepadApp {
    state: AppState,
    activation: WindowActivation,
    worker_tx: mpsc::Sender<Outcome>,
    worker_rx: mpsc::Receiver<Outcome>,
    exit: Option<Exit>,
    queued_save: bool,
    snapshot: Option<Tabs>,
    active_tab: Option<u64>,
    last_focused_closed_tab: Option<u64>,
    unlock_error: Option<(u64, String)>,
    pending_restore: Option<Config>,
    status_notice: Option<(String, Instant)>,
    dark_mode: bool,
    titlebar_synced: bool,
    word_wrap: bool,
    font_size: f32,
    new_file_window: NewFileWindow,
    backup_window: BackupWindow,
    about_open: bool,
    confirm_dialog: Option<ConfirmDialog>,
    info_messages: VecDeque<InfoDialog>,
}

impl NotepadApp {
    pub fn new(state: AppState, activation: WindowActivation, dark_mode: bool) -> Self {
        let active_tab = state.tabs.keys().into_iter().next();
        let word_wrap = state.config.word_wrap;
        let font_size = if state.config.font_size.is_finite() {
            state.config.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            DEFAULT_FONT_SIZE
        };
        let (worker_tx, worker_rx) = mpsc::channel();
        Self {
            state,
            activation,
            worker_tx,
            worker_rx,
            exit: None,
            queued_save: false,
            snapshot: None,
            active_tab,
            last_focused_closed_tab: None,
            unlock_error: None,
            pending_restore: None,
            status_notice: None,
            dark_mode,
            titlebar_synced: false,
            word_wrap,
            font_size,
            new_file_window: NewFileWindow::default(),
            backup_window: BackupWindow::default(),
            about_open: false,
            confirm_dialog: None,
            info_messages: VecDeque::new(),
        }
    }

    fn set_dark_mode(&mut self, ctx: &egui::Context, dark_mode: bool) {
        self.dark_mode = dark_mode;
        theme::apply_theme(ctx, dark_mode);
        self.state.config.dark_mode = Some(dark_mode);
        let _ = self.state.config.save();
    }

    fn set_word_wrap(&mut self, word_wrap: bool) {
        self.word_wrap = word_wrap;
        self.state.config.word_wrap = word_wrap;
        let _ = self.state.config.save();
    }

    fn set_font_size(&mut self, font_size: f32) {
        let clamped = font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (self.font_size - clamped).abs() > f32::EPSILON {
            self.font_size = clamped;
            self.state.config.font_size = clamped;
            let _ = self.state.config.save();
        }
    }

    fn show_info(&mut self, message: impl Into<String>) {
        self.info_messages.push_back(InfoDialog {
            title: "Information",
            message: message.into(),
        });
    }

    fn show_error(&mut self, message: impl Into<String>) {
        self.info_messages.push_back(InfoDialog {
            title: "Error",
            message: message.into(),
        });
    }

    fn set_notice(&mut self, message: impl Into<String>) {
        self.status_notice = Some((message.into(), Instant::now() + NOTICE_DURATION));
    }

    fn has_modal(&self) -> bool {
        !self.info_messages.is_empty()
            || self.confirm_dialog.is_some()
            || self.new_file_window.open
            || self.backup_window.open
            || self.about_open
    }

    fn ensure_active_tab(&mut self) {
        let keys = self.state.tabs.keys();
        if self
            .active_tab
            .is_none_or(|active| !keys.contains(&active))
        {
            self.active_tab = keys.into_iter().next();
        }
    }

    fn cycle_tab(&mut self, forward: bool) {
        let keys = self.state.tabs.keys();
        if keys.len() <= 1 {
            return;
        }
        let next = match self
            .active_tab
            .and_then(|active| keys.iter().position(|&k| k == active))
        {
            Some(idx) if forward => keys[(idx + 1) % keys.len()],
            Some(idx) => keys[(idx + keys.len() - 1) % keys.len()],
            None => keys[0],
        };
        self.active_tab = Some(next);
    }

    fn spawn(
        &mut self,
        ctx: &egui::Context,
        message: &'static str,
        disk_busy: bool,
        work: impl FnOnce() -> Outcome + Send + 'static,
        failed: impl Fn(AppError) -> Outcome + Send + Sync + 'static,
    ) {
        self.state.operation_status = message;
        self.state.tabs.set_disk_busy(disk_busy);
        let tx = self.worker_tx.clone();
        let wake_ctx = ctx.clone();
        let failed = Arc::new(failed);
        let worker_failed = Arc::clone(&failed);
        let started = thread::Builder::new()
            .name("notepad-storage".into())
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
                    worker_failed(AppError::internal(
                        "The storage operation stopped unexpectedly",
                    ))
                });
                let _ = tx.send(outcome);
                wake_ctx.request_repaint();
            });
        if let Err(error) = started {
            self.finished(ctx, failed(error.into()));
        }
    }

    fn start_save(&mut self, ctx: &egui::Context, backup: bool) {
        let config = backup.then(|| self.state.config.clone());
        self.start_save_with_config(ctx, config);
    }

    fn start_save_with_config(&mut self, ctx: &egui::Context, config: Option<Config>) {
        let tabs = self.state.tabs.clone();
        let backup = config.is_some();
        self.snapshot = backup.then(|| tabs.clone());
        let message = if backup {
            "Saving notes and preparing backup…"
        } else {
            "Saving notes…"
        };
        self.spawn(
            ctx,
            message,
            true,
            move || {
                let (saved, result) = tabs.save();
                match result {
                    Ok(()) => {
                        Outcome::Saved(saved, config.map(|config| (config, BackupArchive::create())))
                    }
                    Err(error) => Outcome::SaveFailed(saved, error),
                }
            },
            Outcome::save_failed,
        );
    }

    fn start_restore(&mut self, ctx: &egui::Context, config: Config) {
        self.snapshot = Some(self.state.tabs.clone());
        self.spawn(
            ctx,
            "Downloading backup from Google Drive…",
            false,
            move || {
                Outcome::Staged((|| {
                    let path = state::docs_path()?;
                    Backup::google_drive()?
                        .prepare_restore((&config.backup_folder, &config.backup_file), &path)
                })())
            },
            |error| Outcome::Staged(Err(error)),
        );
    }

    fn start_unlock(&mut self, ctx: &egui::Context, key: u64) {
        if !self.state.operation_status.is_empty()
            || self.state.editing_blocked
            || self.state.tabs.disk_busy()
            || self.exit.is_some()
        {
            return;
        }
        let Some(mut tab) = self.state.tabs.try_get(key).cloned() else {
            return;
        };
        self.state.editing_blocked = true;
        self.spawn(
            ctx,
            "Unlocking note…",
            true,
            move || {
                let res = tab.open().map(|()| tab);
                Outcome::Unlocked(key, res)
            },
            move |error| Outcome::Unlocked(key, Err(error)),
        );
    }

    fn request_save(&mut self, ctx: &egui::Context) {
        if self.exit.is_none() {
            if self.state.operation_status.is_empty() {
                self.start_save(ctx, self.state.config.auto_backup);
            } else {
                self.queued_save = true;
                self.state.operation_status = "Operation in progress. Save queued…";
            }
        }
    }

    fn request_exit(&mut self, ctx: &egui::Context, backup: bool) {
        if self.exit.is_some() {
            return;
        }
        if self.state.operation_status.is_empty() {
            self.save_for_exit(ctx, backup);
        } else {
            self.exit = Some(Exit::Waiting);
            self.state.operation_status = "Finishing the current operation before exit…";
        }
    }

    fn save_for_exit(&mut self, ctx: &egui::Context, backup: bool) {
        self.exit = Some(Exit::Saving);
        self.queued_save = false;
        self.state.editing_blocked = true;
        self.start_save(ctx, backup);
    }

    fn approve_exit(&mut self, ctx: &egui::Context) {
        self.exit = Some(Exit::Approved);
        self.state.editing_blocked = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn fail(&mut self, message: String, saving: bool) {
        if self.exit.take().is_none() {
            self.show_error(message);
            return;
        }

        self.queued_save = false;
        self.state.editing_blocked = true;
        let action_label = if saving {
            "Exit without saving"
        } else {
            "Save locally and exit"
        };
        self.exit = Some(Exit::Confirming {
            save_failed: saving,
        });
        self.confirm_dialog = Some(ConfirmDialog {
            title: "Exit Notepad",
            message,
            action_label,
            destructive: saving,
            kind: ConfirmKind::Exit {
                save_failed: saving,
            },
        });
    }

    fn finished(&mut self, ctx: &egui::Context, result: Outcome) {
        self.state.operation_status = "";
        self.state.tabs.set_disk_busy(false);
        let mut backup_current = false;
        match result {
            Outcome::Saved(saved, backup) => {
                self.state.tabs.record_saved(saved);
                self.state.tabs.saved();
                if let Some((config, archive)) = backup {
                    match archive {
                        Ok(archive) => {
                            let fallback = config.clone();
                            self.spawn(
                                ctx,
                                "Backing up to Google Drive…",
                                false,
                                move || {
                                    let result = (|| {
                                        Backup::google_drive()?.backup(
                                            (&config.backup_folder, &config.backup_file),
                                            &archive,
                                        )
                                    })();
                                    Outcome::Uploaded(result, config)
                                },
                                move |error| Outcome::Uploaded(Err(error), fallback.clone()),
                            );
                            return;
                        }
                        Err(error) => self.backup_failed(error),
                    }
                } else {
                    self.set_notice("All notes saved");
                }
            }
            Outcome::SaveFailed(saved, error) => {
                self.state.tabs.record_saved(saved);
                self.fail(
                    format!("Could not save all notes locally. {error}"),
                    true,
                );
            }
            Outcome::Uploaded(Err(error), _) => self.backup_failed(error),
            Outcome::Uploaded(Ok(()), config) => {
                self.set_notice("Backup uploaded to Google Drive");
                backup_current = self
                    .snapshot
                    .as_ref()
                    .is_some_and(|tabs| self.state.tabs.same_notes(tabs))
                    && config.backup_folder == self.state.config.backup_folder
                    && config.backup_file == self.state.config.backup_file;
            }
            Outcome::Staged(Ok(restore)) => {
                if self.exit.is_none()
                    && self
                        .snapshot
                        .as_ref()
                        .is_some_and(|tabs| self.state.tabs.same_notes(tabs))
                {
                    self.state.editing_blocked = true;
                    let tabs = self.state.tabs.clone();
                    self.spawn(
                        ctx,
                        "Applying restored notes…",
                        true,
                        move || {
                            let (saved, result) = tabs.save();
                            if let Err(error) = result {
                                return Outcome::SaveFailed(saved, error);
                            }
                            Outcome::Published(
                                saved,
                                restore.publish(|paths| {
                                    paths.iter().map(|path| Tab::load(0, path)).collect()
                                }),
                            )
                        },
                        Outcome::save_failed,
                    );
                } else {
                    if self.exit.is_none() {
                        self.show_info(
                            "Notes changed during the download. Restore was canceled. Try restoring again when you are ready to replace those notes.",
                        );
                    }
                    self.spawn(
                        ctx,
                        "Discarding downloaded backup…",
                        false,
                        move || {
                            drop(restore);
                            Outcome::Discarded
                        },
                        |_| Outcome::Discarded,
                    );
                }
                return;
            }
            Outcome::Staged(Err(error)) if self.exit.is_none() => {
                self.show_error(format!(
                    "Could not download or prepare the backup. {error}"
                ));
            }
            Outcome::Staged(Err(_)) | Outcome::Discarded => (),
            Outcome::Published(saved, result) => {
                self.state.tabs.record_saved(saved);
                self.state.tabs.saved();
                match result {
                    Ok(tabs) => {
                        self.state.tabs.merge_restored(tabs);
                        self.ensure_active_tab();
                        self.set_notice("Backup restored");
                    }
                    Err(error) => {
                        self.exit = None;
                        let save_status = if matches!(error, AppError::RestoreRollbackFailed { .. })
                            && std::mem::take(&mut self.queued_save)
                        {
                            " The queued save was canceled."
                        } else {
                            ""
                        };
                        self.show_error(format!(
                            "Could not restore the backup.{save_status} {error}"
                        ));
                    }
                }
            }
            Outcome::Unlocked(key, Ok(unlocked_tab)) => {
                if let Some(tab) = self.state.tabs.try_get_mut(key) {
                    tab.update(&unlocked_tab);
                }
                self.unlock_error = None;
                self.last_focused_closed_tab = None;
            }
            Outcome::Unlocked(key, Err(error)) => {
                if self.exit.is_none() {
                    self.unlock_error = Some((key, error.to_string()));
                    self.last_focused_closed_tab = None;
                }
            }
            Outcome::Locked(key, Ok(locked_tab)) => {
                if let Some(tab) = self.state.tabs.try_get_mut(key) {
                    tab.update(&locked_tab);
                }
                self.last_focused_closed_tab = None;
                self.unlock_error = None;
                self.set_notice("Note locked");
            }
            Outcome::Locked(_, Err(error)) => {
                if self.exit.is_none() {
                    self.show_error(format!("Could not lock note: {error}"));
                }
            }
        }

        self.snapshot = None;
        match self.exit {
            Some(Exit::Saving) => self.approve_exit(ctx),
            Some(Exit::Waiting) if backup_current => self.approve_exit(ctx),
            Some(Exit::Waiting) => self.save_for_exit(ctx, self.state.config.auto_backup),
            Some(Exit::Confirming { .. } | Exit::Approved) => (),
            None => {
                self.state.editing_blocked = false;
                if std::mem::take(&mut self.queued_save) {
                    self.start_save(ctx, self.state.config.auto_backup);
                }
            }
        }
    }

    fn backup_failed(&mut self, error: AppError) {
        self.fail(
            format!("The requested notes were saved locally. Google Drive backup failed. {error}"),
            false,
        );
    }

    fn request_remove_tab(&mut self, key: u64) {
        let Some(tab) = self.state.tabs.try_get(key) else {
            return;
        };
        let tab_name = tab.name.clone();
        self.confirm_dialog = Some(ConfirmDialog {
            title: "Delete note",
            message: format!("Delete \"{tab_name}\"? This removes the note file."),
            action_label: "Delete",
            destructive: true,
            kind: ConfirmKind::RemoveTab(key),
        });
    }

    fn lock_tab(&mut self, ctx: &egui::Context, key: u64) {
        if !self.state.operation_status.is_empty()
            || self.state.editing_blocked
            || self.state.tabs.disk_busy()
            || self.exit.is_some()
        {
            return;
        }
        let Some(mut tab) = self.state.tabs.try_get(key).cloned() else {
            return;
        };
        self.state.editing_blocked = true;
        self.spawn(
            ctx,
            "Locking note…",
            true,
            move || {
                let res = tab.lock().map(|()| tab);
                Outcome::Locked(key, res)
            },
            move |error| Outcome::Locked(key, Err(error)),
        );
    }

    fn show_menu_bar(&mut self, ui: &mut egui::Ui) {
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
                        if ui
                            .add_enabled(
                                !self.state.editing_blocked,
                                egui::Button::new("New note").shortcut_text("Ctrl+N"),
                            )
                            .clicked()
                        {
                            self.new_file_window.open();
                            ui.close();
                        }

                        if ui
                            .add_enabled(
                                self.exit.is_none(),
                                egui::Button::new("Save all").shortcut_text("Ctrl+S"),
                            )
                            .clicked()
                        {
                            self.request_save(&ctx);
                            ui.close();
                        }

                        if ui
                            .add_enabled(
                                self.exit != Some(Exit::Approved),
                                egui::Button::new("Backups…"),
                            )
                            .clicked()
                        {
                            self.backup_window.open(&self.state.config);
                            ui.close();
                        }

                        ui.separator();

                        if ui.button("Exit").clicked() {
                            self.request_exit(&ctx, self.state.config.auto_backup);
                            ui.close();
                        }
                    });

                    ui.menu_button("View", |ui| {
                        let mut word_wrap = self.word_wrap;
                        if ui.checkbox(&mut word_wrap, "Word wrap").clicked() {
                            self.set_word_wrap(word_wrap);
                            ui.close();
                        }
                        let mut dark_mode = self.dark_mode;
                        if ui.checkbox(&mut dark_mode, "Dark mode").clicked() {
                            self.set_dark_mode(&ctx, dark_mode);
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add(egui::Button::new("Zoom in").shortcut_text("Ctrl++"))
                            .clicked()
                        {
                            self.set_font_size(self.font_size + 1.0);
                            ui.close();
                        }
                        if ui
                            .add(egui::Button::new("Zoom out").shortcut_text("Ctrl+-"))
                            .clicked()
                        {
                            self.set_font_size(self.font_size - 1.0);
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
                            self.exit != Some(Exit::Approved),
                            egui::Button::new("About").frame(false),
                        )
                        .clicked()
                    {
                        self.about_open = true;
                    }
                });
            });
    }

    fn show_tabs_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let keys = self.state.tabs.keys();
        let disk_busy = self.state.tabs.disk_busy();
        let editing_blocked = self.state.editing_blocked;
        let operation_busy = !self.state.operation_status.is_empty();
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
                                                    !editing_blocked && !disk_busy,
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
                                                    !disk_busy && !operation_busy,
                                                    egui::Button::new("Lock note"),
                                                )
                                                .clicked()
                                        {
                                            tab_to_lock = Some(key);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                !disk_busy,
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
            self.lock_tab(&ctx, key);
        }
        if let Some(key) = tab_to_remove {
            self.request_remove_tab(key);
        }
        if open_new_file {
            self.new_file_window.open();
        }
    }

    fn show_status_bar(&mut self, ui: &mut egui::Ui) {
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
        let active_meta = self.active_tab.and_then(|key| {
            let tab = self.state.tabs.try_get(key)?;
            Some(match &tab.content {
                TabContent::Clear { text } => {
                    let lines = text.lines().count().max(1);
                    let chars = text.chars().count();
                    (key, "Plain text", false, Some((lines, chars)))
                }
                TabContent::Opened { text, .. } => {
                    let lines = text.lines().count().max(1);
                    let chars = text.chars().count();
                    (key, "Encrypted (Unlocked)", true, Some((lines, chars)))
                }
                TabContent::Closed { .. } => (key, "Encrypted (Locked)", false, None),
            })
        });

        let editing_blocked = self.state.editing_blocked;
        let disk_busy = self.state.tabs.disk_busy();
        let operation_busy = !self.state.operation_status.is_empty();

        egui::Panel::bottom("status_bar")
            .frame(
                egui::Frame::NONE
                    .fill(palette.chrome_bg)
                    .inner_margin(egui::Margin::symmetric(12, 5))
                    .stroke(egui::Stroke::new(1.0, palette.border_subtle)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if !self.state.operation_status.is_empty() {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new(self.state.operation_status)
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
                        let wrap_label = if self.word_wrap { "Wrap: On" } else { "Wrap: Off" };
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
                            self.set_word_wrap(!self.word_wrap);
                        }

                        if let Some((_, kind_label, can_lock, counts)) = active_meta {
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
                            if can_lock {
                                ui.label(
                                    egui::RichText::new("·")
                                        .small()
                                        .color(palette.text_muted),
                                );
                                if ui
                                    .add_enabled(
                                        !editing_blocked && !disk_busy && !operation_busy,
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
                self.lock_tab(&ctx, key);
            }
        }
    }

    fn show_editor(&mut self, ui: &mut egui::Ui) {
        let editing_blocked = self.state.editing_blocked;
        let operation_busy = !self.state.operation_status.is_empty();
        let active_tab = self.active_tab;
        let can_autofocus_password = !editing_blocked && !self.has_modal();
        let palette = Palette::for_visuals(ui.visuals());
        let font_size = self.font_size;
        let word_wrap = self.word_wrap;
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
                            if self.last_focused_closed_tab == Some(key) {
                                self.last_focused_closed_tab = None;
                            }
                            if self
                                .unlock_error
                                .as_ref()
                                .is_some_and(|(err_key, _)| *err_key == key)
                            {
                                self.unlock_error = None;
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
                        TabContent::Closed { password } => {
                            let available_rect = ui.available_rect_before_wrap();
                            let card_width = 340.0_f32.min(available_rect.width() - 32.0);
                            let has_error = self
                                .unlock_error
                                .as_ref()
                                .is_some_and(|(err_key, _)| *err_key == key);
                            let card_height = if has_error { 210.0 } else { 184.0 };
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
                                            if self
                                                .unlock_error
                                                .as_ref()
                                                .is_some_and(|(err_key, _)| *err_key == key)
                                            {
                                                self.unlock_error = None;
                                            }
                                        }

                                        if editing_blocked && response.has_focus() {
                                            ui.memory_mut(|m| m.surrender_focus(response.id));
                                        } else if can_autofocus_password
                                            && self.last_focused_closed_tab != Some(key)
                                        {
                                            response.request_focus();
                                            self.last_focused_closed_tab = Some(key);
                                        }

                                        if let Some((err_key, err_msg)) = &self.unlock_error {
                                            if *err_key == key {
                                                ui.add_space(6.0);
                                                ui.label(
                                                    egui::RichText::new(err_msg)
                                                        .small()
                                                        .color(palette.danger),
                                                );
                                            }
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
            self.new_file_window.open();
        }
    }

    fn show_dialogs(&mut self, ctx: &egui::Context) {
        match self.new_file_window.show(ctx, &mut self.state) {
            NewFileAction::None => (),
            NewFileAction::CreateClear => match self.state.add_new_clear_tab() {
                Ok(id) => {
                    self.new_file_window.close(&mut self.state);
                    self.active_tab = Some(id);
                }
                Err(error) => self.new_file_window.set_error(error.to_string()),
            },
            NewFileAction::CreateProtected => match self.state.add_new_protected_tab() {
                Ok(id) => {
                    self.new_file_window.close(&mut self.state);
                    self.active_tab = Some(id);
                }
                Err(error) => self.new_file_window.set_error(error.to_string()),
            },
        }

        match self.backup_window.show(ctx, &self.state) {
            BackupAction::None => (),
            BackupAction::MakeBackup(config) => {
                if self.state.operation_status.is_empty() && self.exit.is_none() {
                    self.start_save_with_config(ctx, Some(config));
                }
            }
            BackupAction::RestoreBackup(config) => {
                if self.state.operation_status.is_empty() && self.exit.is_none() {
                    self.pending_restore = Some(config);
                    self.confirm_dialog = Some(ConfirmDialog {
                        title: "Restore backup",
                        message: "Restore notes from Google Drive? Matching local notes will be replaced with the backup versions.".to_owned(),
                        action_label: "Restore",
                        destructive: true,
                        kind: ConfirmKind::RestoreBackup,
                    });
                }
            }
            BackupAction::SaveConfig(config) => {
                self.state.config.auto_backup = config.auto_backup;
                self.state.config.backup_folder = config.backup_folder;
                self.state.config.backup_file = config.backup_file;
                if let Err(error) = self.state.config.save() {
                    self.show_error(format!("Cannot save configs: {error}"));
                } else {
                    self.set_notice("Backup settings saved");
                }
            }
        }

        about_window::show(ctx, &mut self.about_open);

        if !self.info_messages.is_empty() {
            dialogs::show_information(ctx, &mut self.info_messages);
        } else {
            match dialogs::show_confirm(ctx, &mut self.confirm_dialog) {
                ConfirmResponse::Pending => (),
                ConfirmResponse::Confirmed(ConfirmKind::RemoveTab(key)) => {
                    if !self.state.editing_blocked {
                        if let Err(error) = self.state.tabs.remove(key) {
                            self.show_error(error.to_string());
                        } else {
                            if self
                                .unlock_error
                                .as_ref()
                                .is_some_and(|(err_key, _)| *err_key == key)
                            {
                                self.unlock_error = None;
                            }
                            self.ensure_active_tab();
                        }
                    }
                }
                ConfirmResponse::Canceled(ConfirmKind::RemoveTab(_)) => (),
                ConfirmResponse::Confirmed(ConfirmKind::RestoreBackup) => {
                    if let Some(config) = self.pending_restore.take() {
                        if self.state.operation_status.is_empty() && self.exit.is_none() {
                            self.start_restore(ctx, config);
                        }
                    }
                }
                ConfirmResponse::Canceled(ConfirmKind::RestoreBackup) => {
                    self.pending_restore = None;
                }
                ConfirmResponse::Confirmed(ConfirmKind::Exit { save_failed }) => {
                    if matches!(self.exit, Some(Exit::Confirming { .. })) {
                        if save_failed {
                            self.approve_exit(ctx);
                        } else {
                            self.save_for_exit(ctx, false);
                        }
                    }
                }
                ConfirmResponse::Canceled(ConfirmKind::Exit { .. }) => {
                    if matches!(self.exit, Some(Exit::Confirming { .. })) {
                        self.exit = None;
                        self.state.editing_blocked = false;
                    }
                }
            }
        }
    }
}

impl eframe::App for NotepadApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.titlebar_synced {
            theme::apply_native_titlebar_theme(self.dark_mode);
            self.titlebar_synced = true;
        }

        while let Ok(outcome) = self.worker_rx.try_recv() {
            self.finished(ctx, outcome);
        }

        if let Some(acknowledge) = self.activation.take_pending() {
            if self.exit != Some(Exit::Approved) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                let _ = acknowledge.send(());
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) && self.exit != Some(Exit::Approved) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_exit(ctx, self.state.config.auto_backup);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if !self.has_modal() {
            if !self.state.editing_blocked
                && ctx.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::N,
                    ))
                })
            {
                self.new_file_window.open();
            }
            if self.exit.is_none()
                && ctx.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::S,
                    ))
                })
            {
                self.request_save(&ctx);
            }
            if !self.state.editing_blocked {
                if ctx.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::Tab,
                    ))
                }) {
                    self.cycle_tab(false);
                } else if ctx.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::Tab,
                    ))
                }) {
                    self.cycle_tab(true);
                }
            }
            if ctx.input_mut(|i| {
                i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Plus,
                )) || i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Equals,
                ))
            }) {
                self.set_font_size(self.font_size + 1.0);
            }
            if ctx.input_mut(|i| {
                i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Minus,
                ))
            }) {
                self.set_font_size(self.font_size - 1.0);
            }
            if ctx.input_mut(|i| {
                i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Num0,
                ))
            }) {
                self.set_font_size(DEFAULT_FONT_SIZE);
            }
        }

        self.ensure_active_tab();
        self.show_menu_bar(ui);
        self.show_tabs_bar(ui);
        self.show_status_bar(ui);
        self.show_editor(ui);
        self.show_dialogs(&ctx);
    }
}
