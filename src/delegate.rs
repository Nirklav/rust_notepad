use std::panic::{catch_unwind, AssertUnwindSafe};
use std::{sync::Arc, thread};

use druid::{
    commands, AppDelegate, Command, DelegateCtx, Env, Handled, Selector, SingleUse, Target,
    WindowHandle, WindowId,
};

use crate::backups::{Backup, BackupArchive, PreparedRestore};
use crate::commands::{MAKE_BACKUP, REQUEST_EXIT, RESTORE_BACKUP, SHOW_BACKUPS, SHOW_MAIN_WINDOW};
use crate::ipc::ipc_command::WindowActivation;
use crate::state::{
    self,
    config::Config,
    tab::Tab,
    tabs::{SavedNotes, Tabs},
};
use crate::{windows, AppError, AppState};

const FINISHED: Selector<SingleUse<Outcome>> = Selector::new("notepad.work_finished");
const CONFIRM_EXIT: Selector<WindowId> = Selector::new("notepad.confirm_exit");
const CHECK_EXIT_PROMPT: Selector<(WindowId, String)> = Selector::new("notepad.check_exit_prompt");

enum Outcome {
    Saved(SavedNotes, Option<(Config, Result<BackupArchive, AppError>)>),
    SaveFailed(SavedNotes, AppError),
    Uploaded(Result<(), AppError>, Config),
    Staged(Result<PreparedRestore, AppError>),
    Published(SavedNotes, Result<Vec<Tab>, AppError>),
    Discarded,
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
    Confirming {
        window: WindowId,
        save_failed: bool,
        opened: bool,
    },
    Approved,
}

pub struct Delegate {
    main: Option<(WindowId, WindowHandle)>,
    activation: WindowActivation,
    exit: Option<Exit>,
    queued_save: bool,
    snapshot: Option<Tabs>,
}

impl Delegate {
    pub fn new(activation: WindowActivation) -> Self {
        Self {
            main: None,
            activation,
            exit: None,
            queued_save: false,
            snapshot: None,
        }
    }

    fn spawn(
        &mut self,
        ctx: &mut DelegateCtx,
        state: &mut AppState,
        message: &'static str,
        disk_busy: bool,
        work: impl FnOnce() -> Outcome + Send + 'static,
        failed: impl Fn(AppError) -> Outcome + Send + Sync + 'static,
    ) {
        state.operation_status = message;
        state.tabs.set_disk_busy(disk_busy);
        let sink = ctx.get_external_handle();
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
                // The pinned Druid version schedules the command before it enqueues it.
                // Submit on the UI thread so the idle wake cannot run ahead of the queue push.
                sink.clone().add_idle_callback::<AppState>(move |_| {
                    let _ = sink.submit_command(FINISHED, SingleUse::new(outcome), Target::Global);
                });
            });
        if let Err(error) = started {
            self.finished(ctx, state, failed(error.into()));
        }
    }

    fn start_save(&mut self, ctx: &mut DelegateCtx, state: &mut AppState, backup: bool) {
        let tabs = state.tabs.clone();
        self.snapshot = backup.then(|| tabs.clone());
        let config = backup.then(|| state.config.clone());
        let message = if backup {
            "Saving notes and preparing backup…"
        } else {
            "Saving notes…"
        };
        self.spawn(
            ctx,
            state,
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

    fn start_restore(&mut self, ctx: &mut DelegateCtx, state: &mut AppState) {
        self.snapshot = Some(state.tabs.clone());
        let config = state.config.clone();
        self.spawn(
            ctx,
            state,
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

    fn request_exit(&mut self, ctx: &mut DelegateCtx, state: &mut AppState, backup: bool) {
        if let Some(Exit::Confirming { window, .. }) = self.exit {
            ctx.submit_command(commands::SHOW_WINDOW.to(window));
        }
        if self.exit.is_some() {
            return;
        }
        if state.operation_status.is_empty() {
            self.save_for_exit(ctx, state, backup);
        } else {
            self.exit = Some(Exit::Waiting);
            state.operation_status = "Finishing the current operation before exit…";
        }
    }

    fn save_for_exit(&mut self, ctx: &mut DelegateCtx, state: &mut AppState, backup: bool) {
        self.exit = Some(Exit::Saving);
        self.queued_save = false;
        state.editing_blocked = true;
        self.start_save(ctx, state, backup);
    }

    fn approve_exit(&mut self, ctx: &mut DelegateCtx, state: &mut AppState) {
        self.exit = Some(Exit::Approved);
        state.editing_blocked = true;
        // Druid can retain a pending entry after native window creation fails.
        ctx.submit_command(commands::QUIT_APP);
    }

    fn fail(&mut self, ctx: &mut DelegateCtx, state: &mut AppState, message: String, saving: bool) {
        if self.exit.take().is_none() {
            ctx.new_window(windows::information_window::new(message));
            return;
        }

        self.queued_save = false;
        state.editing_blocked = true;
        let label = if saving {
            "Exit without saving"
        } else {
            "Save locally and exit"
        };
        let prompt = windows::dialog_window::with_action(
            &message,
            label,
            |ctx, _state: &mut AppState, _env| {
                ctx.submit_command(CONFIRM_EXIT.with(ctx.window_id()));
            },
        );
        let window = prompt.id;
        self.exit = Some(Exit::Confirming {
            window,
            save_failed: saving,
            opened: false,
        });
        ctx.new_window(prompt);
        // Native creation can drain Druid's command queue again before window_added.
        // Check from a posted idle callback after the current Windows message returns.
        let sink = ctx.get_external_handle();
        sink.clone().add_idle_callback::<AppState>(move |_| {
            let _ = sink.submit_command(CHECK_EXIT_PROMPT, (window, message), Target::Global);
        });
    }

    fn finished(&mut self, ctx: &mut DelegateCtx, state: &mut AppState, result: Outcome) {
        state.operation_status = "";
        state.tabs.set_disk_busy(false);
        let mut backup_current = false;
        match result {
            Outcome::Saved(saved, backup) => {
                state.tabs.record_saved(saved);
                state.tabs.saved();
                if let Some((config, archive)) = backup {
                    match archive {
                        Ok(archive) => {
                            let fallback = config.clone();
                            self.spawn(
                                ctx,
                                state,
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
                        Err(error) => self.backup_failed(ctx, state, error),
                    }
                }
            }
            Outcome::SaveFailed(saved, error) => {
                state.tabs.record_saved(saved);
                self.fail(
                    ctx,
                    state,
                    format!("Could not save all notes locally. {error}"),
                    true,
                );
            }
            Outcome::Uploaded(Err(error), _) => self.backup_failed(ctx, state, error),
            Outcome::Uploaded(Ok(()), config) => {
                backup_current = self
                    .snapshot
                    .as_ref()
                    .is_some_and(|tabs| state.tabs.same_notes(tabs))
                    && config.backup_folder == state.config.backup_folder
                    && config.backup_file == state.config.backup_file;
            }
            Outcome::Staged(Ok(restore)) => {
                if self.exit.is_none()
                    && self
                        .snapshot
                        .as_ref()
                        .is_some_and(|tabs| state.tabs.same_notes(tabs))
                {
                    state.editing_blocked = true;
                    let tabs = state.tabs.clone();
                    self.spawn(
                        ctx,
                        state,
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
                        ctx.new_window(windows::information_window::new(
                            "Notes changed during the download. Restore was canceled. Try restoring again when you are ready to replace those notes.",
                        ));
                    }
                    self.spawn(
                        ctx,
                        state,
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
                ctx.new_window(windows::information_window::new(format!(
                    "Could not download or prepare the backup. {error}"
                )));
            }
            Outcome::Staged(Err(_)) | Outcome::Discarded => (),
            Outcome::Published(saved, result) => {
                state.tabs.record_saved(saved);
                state.tabs.saved();
                match result {
                    Ok(tabs) => state.tabs.merge_restored(tabs),
                    Err(error) => {
                        self.exit = None;
                        let save_status = if matches!(error, AppError::RestoreRollbackFailed { .. })
                            && std::mem::take(&mut self.queued_save)
                        {
                            " The queued save was canceled."
                        } else {
                            ""
                        };
                        ctx.new_window(windows::information_window::new(format!(
                            "Could not restore the backup.{save_status} {error}"
                        )));
                    }
                }
            }
        }

        self.snapshot = None;
        match self.exit {
            Some(Exit::Saving) => self.approve_exit(ctx, state),
            Some(Exit::Waiting) if backup_current => self.approve_exit(ctx, state),
            Some(Exit::Waiting) => self.save_for_exit(ctx, state, state.config.auto_backup),
            Some(Exit::Confirming { .. } | Exit::Approved) => (),
            None => {
                state.editing_blocked = false;
                if std::mem::take(&mut self.queued_save) {
                    self.start_save(ctx, state, state.config.auto_backup);
                }
            }
        }
    }

    fn backup_failed(&mut self, ctx: &mut DelegateCtx, state: &mut AppState, error: AppError) {
        self.fail(
            ctx,
            state,
            format!("The requested notes were saved locally. Google Drive backup failed. {error}"),
            false,
        );
    }
}

impl AppDelegate<AppState> for Delegate {
    fn command(
        &mut self,
        ctx: &mut DelegateCtx,
        target: Target,
        cmd: &Command,
        state: &mut AppState,
        _env: &Env,
    ) -> Handled {
        if cmd.is(REQUEST_EXIT)
            || (cmd.is(commands::CLOSE_WINDOW)
                && self
                    .main
                    .as_ref()
                    .is_some_and(|(id, _)| target == Target::Window(*id)))
        {
            if self.exit == Some(Exit::Approved) {
                return Handled::No;
            }
            self.request_exit(ctx, state, state.config.auto_backup);
        } else if let Some(id) = cmd.get(CONFIRM_EXIT) {
            if let Some(Exit::Confirming {
                window,
                save_failed,
                opened: true,
            }) = self.exit
            {
                if *id == window {
                    if save_failed {
                        self.approve_exit(ctx, state);
                    } else {
                        self.save_for_exit(ctx, state, false);
                    }
                }
            }
        } else if let Some((id, message)) = cmd.get(CHECK_EXIT_PROMPT) {
            if matches!(self.exit, Some(Exit::Confirming { window, opened: false, .. }) if window == *id)
            {
                self.exit = None;
                state.editing_blocked = false;
                ctx.new_window(windows::information_window::new(format!(
                    "Exit was canceled because the confirmation window could not open. {message}"
                )));
            }
        } else if let Some(result) = cmd.get(FINISHED) {
            if let Some(result) = result.take() {
                self.finished(ctx, state, result);
            }
        } else if cmd.is(commands::SAVE_FILE) {
            if self.exit.is_none() {
                if state.operation_status.is_empty() {
                    self.start_save(ctx, state, state.config.auto_backup);
                } else {
                    self.queued_save = true;
                    state.operation_status = "Operation in progress. Save queued…";
                }
            }
        } else if cmd.is(MAKE_BACKUP) || cmd.is(RESTORE_BACKUP) {
            if state.operation_status.is_empty() && self.exit.is_none() {
                if cmd.is(MAKE_BACKUP) {
                    self.start_save(ctx, state, true);
                } else {
                    self.start_restore(ctx, state);
                }
            }
        } else if cmd.is(commands::NEW_FILE) {
            if !state.editing_blocked {
                ctx.new_window(windows::new_file_window::new());
            }
        } else if cmd.is(SHOW_BACKUPS) {
            if self.exit != Some(Exit::Approved) {
                ctx.new_window(windows::backup_window::new());
            }
        } else if cmd.is(SHOW_MAIN_WINDOW) {
            if let (Some(acknowledge), Some((_, handle))) =
                (self.activation.take_pending(), &self.main)
            {
                if self.exit != Some(Exit::Approved) {
                    handle.bring_to_front_and_focus();
                    let _ = acknowledge.send(());
                }
            }
        } else if cmd.is(commands::SHOW_ABOUT) {
            if self.exit != Some(Exit::Approved) {
                ctx.new_window(windows::about_window::new());
            }
        } else {
            return Handled::No;
        }
        Handled::Yes
    }

    fn window_added(
        &mut self,
        id: WindowId,
        handle: WindowHandle,
        _: &mut AppState,
        _: &Env,
        ctx: &mut DelegateCtx,
    ) {
        if let Some(Exit::Confirming { window, opened, .. }) = &mut self.exit {
            if *window == id {
                *opened = true;
            }
        }
        if self.main.is_none() {
            self.main = Some((id, handle));
            if self.activation.has_pending() {
                ctx.submit_command(SHOW_MAIN_WINDOW);
            }
        }
    }

    fn window_removed(&mut self, id: WindowId, state: &mut AppState, _: &Env, _: &mut DelegateCtx) {
        if self.main.as_ref().is_some_and(|(main, _)| *main == id) {
            self.main = None;
        }
        if matches!(self.exit, Some(Exit::Confirming { window, .. }) if window == id) {
            self.exit = None;
            state.editing_blocked = false;
        }
    }
}
