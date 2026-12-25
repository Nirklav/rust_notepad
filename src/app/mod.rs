mod chrome;
mod dialogs;
mod editor;
mod worker;

use std::collections::VecDeque;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::ipc::ipc_command::WindowActivation;
use crate::state::{app_state::AppState, config::Config, tabs::Tabs};
use crate::ui::theme;
use crate::windows::{
    backup_window::BackupWindow,
    dialogs::{ConfirmDialog, InfoDialog},
    new_file_window::NewFileWindow,
};

use worker::{Exit, Outcome};

const DEFAULT_FONT_SIZE: f32 = 14.0;
const MIN_FONT_SIZE: f32 = 11.0;
const MAX_FONT_SIZE: f32 = 28.0;
const NOTICE_DURATION: Duration = Duration::from_secs(3);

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
