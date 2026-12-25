#![windows_subsystem = "windows"]

mod aes;
mod app;
mod backups;
mod encrypted_note;
mod error;
mod gen;
mod hash;
mod ipc;
mod secure;
mod state;
mod ui;
mod windows;

use std::env;
use std::error::Error;
use std::io::{self, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use named_lock::{NamedLock, NamedLockGuard};

use crate::app::NotepadApp;
use crate::backups::google_drive::GoogleDrive;
use crate::error::AppError;
use crate::ipc::ipc_command::{IpcCommand, WindowActivation};
use crate::ipc::Ipc;
use crate::state::app_state::AppState;

fn main() -> Result<(), Box<dyn Error>> {
    let named_lock = NamedLock::create("notepad")?;
    let Some(_guard) = lock_or_activate(&named_lock)? else {
        return Ok(());
    };

    // Reserve the port before loading notes or creating the window.
    let listener = Ipc::bind();
    let activation = WindowActivation::default();
    let pending_activation = activation.clone();
    let _ipc = match listener.and_then(|listener| {
        Ipc::start(listener, move |command, acknowledge| {
            command.execute(&pending_activation, acknowledge);
        })
    }) {
        Ok(ipc) => Some(ipc),
        Err(error) => {
            let _ = writeln!(io::stderr(), "Could not start the IPC listener. {error}");
            None
        }
    };

    let app_state = AppState::load()?;
    let width = if app_state.config.width.is_finite() {
        app_state.config.width.max(520.0)
    } else {
        1000.0
    };
    let height = if app_state.config.height.is_finite() {
        app_state.config.height.max(360.0)
    } else {
        660.0
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Notepad")
        .with_inner_size([width, height])
        .with_min_inner_size([520.0, 360.0]);
    if let Some(icon) = ui::theme::load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "Notepad",
        options,
        Box::new(move |cc| {
            let dark_mode = app_state
                .config
                .dark_mode
                .unwrap_or_else(|| cc.egui_ctx.global_style().visuals.dark_mode);
            ui::theme::apply_theme(&cc.egui_ctx, dark_mode);
            activation.attach(cc.egui_ctx.clone());
            Ok(Box::new(NotepadApp::new(app_state, activation)))
        }),
    )?;

    Ok(())
}

fn lock_or_activate(named_lock: &NamedLock) -> Result<Option<NamedLockGuard<'_>>, Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match named_lock.try_lock() {
            Ok(guard) => return Ok(Some(guard)),
            Err(named_lock::Error::WouldBlock) => (),
            Err(error) => return Err(error.into()),
        }

        match Ipc::send(&IpcCommand::ShowWindow) {
            Ok(()) => return Ok(None),
            Err(error) if Instant::now() >= deadline => {
                match named_lock.try_lock() {
                    Ok(guard) => return Ok(Some(guard)),
                    Err(named_lock::Error::WouldBlock) => (),
                    Err(lock_error) => return Err(lock_error.into()),
                }
                return Err(io::Error::other(format!(
                    "Could not activate the running Notepad instance. {error}"
                ))
                .into());
            }
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

pub fn exe_directory() -> Result<PathBuf, AppError> {
    let mut executable = env::current_exe()?;
    executable.pop();
    Ok(executable)
}
