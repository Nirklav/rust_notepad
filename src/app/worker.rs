use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{mpsc, Arc};
use std::thread;

use eframe::egui;

use crate::backups::{Backup, BackupArchive, PreparedRestore};
use crate::error::AppError;
use crate::state::{self, config::Config, tab::Tab, tab_content::TabContent, tabs::{SavedNotes, Tabs}};
use crate::windows::dialogs::{ConfirmDialog, ConfirmKind};

use super::{editor, NotepadApp};

pub(super) struct Worker {
    tx: mpsc::Sender<Outcome>,
    rx: mpsc::Receiver<Outcome>,
    pub(super) exit: Option<Exit>,
    queued_save: bool,
    snapshot: Option<Tabs>,
}

impl Worker {
    pub(super) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            exit: None,
            queued_save: false,
            snapshot: None,
        }
    }

    pub(super) fn try_recv(&self) -> Result<Outcome, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

pub(super) enum Outcome {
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
pub(super) enum Exit {
    Waiting,
    Saving,
    Confirming { save_failed: bool },
    Approved,
}

impl NotepadApp {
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
        let tx = self.worker.tx.clone();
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

    pub(super) fn start_save_with_config(&mut self, ctx: &egui::Context, config: Option<Config>) {
        let tabs = self.state.tabs.clone();
        let backup = config.is_some();

        self.worker.snapshot = backup.then(|| tabs.clone());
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

    pub(super) fn start_restore(&mut self, ctx: &egui::Context, config: Config) {
        self.worker.snapshot = Some(self.state.tabs.clone());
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

    pub(super) fn start_unlock(&mut self, ctx: &egui::Context, key: u64) {
        if !self.state.operation_status.is_empty()
            || self.state.editing_blocked
            || self.state.tabs.disk_busy()
            || self.worker.exit.is_some()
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

    pub(super) fn lock_tab(&mut self, ctx: &egui::Context, key: u64) {
        if !self.state.operation_status.is_empty()
            || self.state.editing_blocked
            || self.state.tabs.disk_busy()
            || self.worker.exit.is_some()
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

    pub(super) fn request_save(&mut self, ctx: &egui::Context) {
        if self.worker.exit.is_none() {
            if self.state.operation_status.is_empty() {
                self.start_save(ctx, self.state.config.auto_backup);
            } else {
                self.worker.queued_save = true;
                self.state.operation_status = "Operation in progress. Save queued…";
            }
        }
    }

    pub(super) fn request_exit(&mut self, ctx: &egui::Context, backup: bool) {
        if self.worker.exit.is_some() {
            return;
        }

        if self.state.operation_status.is_empty() {
            self.save_for_exit(ctx, backup);
        } else {
            self.worker.exit = Some(Exit::Waiting);
            self.state.operation_status = "Finishing the current operation before exit…";
        }
    }

    pub(super) fn save_for_exit(&mut self, ctx: &egui::Context, backup: bool) {
        self.worker.exit = Some(Exit::Saving);
        self.worker.queued_save = false;
        self.state.editing_blocked = true;
        self.start_save(ctx, backup);
    }

    pub(super) fn approve_exit(&mut self, ctx: &egui::Context) {
        self.worker.exit = Some(Exit::Approved);
        self.state.editing_blocked = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn fail(&mut self, message: String, saving: bool) {
        if self.worker.exit.take().is_none() {
            self.show_error(message);
            return;
        }

        self.worker.queued_save = false;
        self.state.editing_blocked = true;
        let action_label = if saving {
            "Exit without saving"
        } else {
            "Save locally and exit"
        };
        self.worker.exit = Some(Exit::Confirming {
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

    pub(super) fn finished(&mut self, ctx: &egui::Context, result: Outcome) {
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
                    .worker
                    .snapshot
                    .as_ref()
                    .is_some_and(|tabs| self.state.tabs.same_notes(tabs))
                    && config.backup_folder == self.state.config.backup_folder
                    && config.backup_file == self.state.config.backup_file;
            }
            Outcome::Staged(Ok(restore)) => {
                if self.worker.exit.is_none()
                    && self
                        .worker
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
                    if self.worker.exit.is_none() {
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
            Outcome::Staged(Err(error)) if self.worker.exit.is_none() => {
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
                        self.editors.clear();
                        self.ensure_active_tab();
                        self.set_notice("Backup restored");
                    }
                    Err(error) => {
                        self.worker.exit = None;
                        let save_status = if matches!(error, AppError::RestoreRollbackFailed { .. })
                            && std::mem::take(&mut self.worker.queued_save)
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
                self.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx);
            }
            Outcome::Unlocked(key, Err(error)) => {
                if self.worker.exit.is_none() {
                    if let Some(tab) = self.state.tabs.try_get_mut(key) {
                        if let TabContent::Closed {
                            error: tab_error, ..
                        } = &mut tab.content
                        {
                            *tab_error = Some(error.to_string());
                        }
                    }
                    editor::clear_last_focused_closed_tab(ctx);
                }
            }
            Outcome::Locked(key, Ok(locked_tab)) => {
                if let Some(tab) = self.state.tabs.try_get_mut(key) {
                    tab.update(&locked_tab);
                }
                self.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx);
                self.set_notice("Note locked");
            }
            Outcome::Locked(_, Err(error)) => {
                if self.worker.exit.is_none() {
                    self.show_error(format!("Could not lock note: {error}"));
                }
            }
        }

        self.worker.snapshot = None;
        match self.worker.exit {
            Some(Exit::Saving) => self.approve_exit(ctx),
            Some(Exit::Waiting) if backup_current => self.approve_exit(ctx),
            Some(Exit::Waiting) => self.save_for_exit(ctx, self.state.config.auto_backup),
            Some(Exit::Confirming { .. } | Exit::Approved) => (),
            None => {
                self.state.editing_blocked = false;
                if std::mem::take(&mut self.worker.queued_save) {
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
}
