mod chrome;
mod dialogs;
mod editor;
mod operations;

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::ipc::ipc_command::IpcTarget;
use crate::state::app_state::AppState;
use crate::tasks::{self, HasTaskRunner, TaskRunner, UiQueue};
use crate::ui::text_editor::EditorState;
use crate::ui::theme;
use crate::windows::{
    backup_window::BackupWindow,
    dialogs::{ConfirmDialog, InfoDialog},
    new_file_window::NewFileWindow,
};

use operations::AppResource;

const DEFAULT_FONT_SIZE: f32 = 14.0;
const MIN_FONT_SIZE: f32 = 11.0;
const MAX_FONT_SIZE: f32 = 28.0;
const NOTICE_DURATION: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AppMode {
    Normal,
    Restoring,
    RecoveryRequired,
    Exiting { recovery_required: bool },
    ForceExiting,
}

enum ModalWindow {
    NewFile(NewFileWindow),
    Backup(BackupWindow),
    About,
}

pub struct NotepadApp {
    state: AppState,
    tasks: TaskRunner<Self, AppResource>,
    mode: AppMode,
    editors: HashMap<u64, EditorState>,
    active_tab: Option<u64>,
    status_notice: Option<(String, Instant)>,
    titlebar_synced: bool,
    modal: Option<ModalWindow>,
    confirm_dialog: Option<ConfirmDialog>,
    info_messages: VecDeque<InfoDialog>,
}

impl NotepadApp {
    pub fn new(mut state: AppState, ui_queue: UiQueue<Self>) -> Self {
        let active_tab = state.tabs.keys().into_iter().next();
        state.config.font_size = if state.config.font_size.is_finite() {
            state.config.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            DEFAULT_FONT_SIZE
        };
        Self {
            state,
            tasks: TaskRunner::new(ui_queue),
            mode: AppMode::Normal,
            editors: HashMap::new(),
            active_tab,
            status_notice: None,
            titlebar_synced: false,
            modal: None,
            confirm_dialog: None,
            info_messages: VecDeque::new(),
        }
    }

    fn set_dark_mode(&mut self, ctx: &egui::Context, dark_mode: bool) {
        theme::apply_theme(ctx, dark_mode);
        self.state.config.dark_mode = Some(dark_mode);
        let _ = self.state.config.save();
    }

    fn set_word_wrap(&mut self, word_wrap: bool) {
        self.state.config.word_wrap = word_wrap;
        let _ = self.state.config.save();
    }

    fn set_font_size(&mut self, font_size: f32) {
        let clamped = font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (self.state.config.font_size - clamped).abs() > f32::EPSILON {
            self.state.config.font_size = clamped;
            let _ = self.state.config.save();
        }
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
        !self.info_messages.is_empty() || self.confirm_dialog.is_some() || self.modal.is_some()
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
}

impl HasTaskRunner for NotepadApp {
    type Resource = AppResource;

    fn task_runner_mut(&mut self) -> &mut TaskRunner<Self, Self::Resource> {
        &mut self.tasks
    }
}

impl IpcTarget for NotepadApp {
    fn show_window(&mut self, ctx: &egui::Context, acknowledge: mpsc::Sender<()>) {
        if !self.can_exit_now() {
            if matches!(
                self.mode,
                AppMode::Exiting {
                    recovery_required: false
                }
            ) && !self.has_exit_confirm()
            {
                self.mode = AppMode::Normal;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            let _ = acknowledge.send(());
        }
    }
}

impl eframe::App for NotepadApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.titlebar_synced {
            theme::apply_native_titlebar_theme(ctx.global_style().visuals.dark_mode);
            self.titlebar_synced = true;
        }

        tasks::drain_ui_queue(self, ctx);
        self.try_finish_exit(ctx);

        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested && !self.can_exit_now() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_exit(ctx);
        }

        ctx.input(|i| {
            let vp = i.viewport();
            if vp.minimized != Some(true) && vp.maximized != Some(true) {
                if let Some(rect) = vp.inner_rect {
                    let size = rect.size();
                    if size.x.is_finite() && size.y.is_finite() && size.x >= 1.0 && size.y >= 1.0 {
                        self.state.config.width = size.x.round();
                        self.state.config.height = size.y.round();
                    }
                }
            }
        });
    }

    fn on_exit(&mut self) {
        let _ = self.state.config.save();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if !self.has_modal() {
            let editing_blocked = self.editing_blocked();
            if !editing_blocked
                && ctx.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::N,
                    ))
                })
            {
                self.modal = Some(ModalWindow::NewFile(NewFileWindow::new()));
            }
            if !editing_blocked
                && ctx.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::S,
                    ))
                })
            {
                self.request_save(&ctx);
            }
            if !editing_blocked {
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
                self.set_font_size(self.state.config.font_size + 1.0);
            }
            if ctx.input_mut(|i| {
                i.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::Minus,
                ))
            }) {
                self.set_font_size(self.state.config.font_size - 1.0);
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
