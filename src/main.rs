#![windows_subsystem = "windows"]

extern crate core;

mod state;
mod ui;
mod error;
mod windows;
mod delegate;
mod aes;
mod encrypted_note;
mod hash;
mod gen;
mod backups;
mod commands;
mod secure;
mod ipc;

use std::env;
use std::error::Error;
use std::io::{self, Write};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use druid::AppLauncher;
use named_lock::{NamedLock, NamedLockGuard};

use crate::backups::google_drive::GoogleDrive;
use crate::delegate::Delegate;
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
    let launcher = AppLauncher::with_window(windows::main_window::new());
    let sink = launcher.get_external_handle();
    let activation = WindowActivation::default();
    let pending_activation = activation.clone();
    let _ipc = match listener.and_then(|listener| {
        Ipc::start(listener, move |command, acknowledge| {
            command.execute(&pending_activation, &sink, acknowledge);
        })
    }) {
        Ok(ipc) => Some(ipc),
        Err(error) => {
            let _ = writeln!(io::stderr(), "Could not start the IPC listener. {error}");
            None
        }
    };

    launcher
        .log_to_console()
        .delegate(Delegate::new(activation))
        .launch(AppState::load()?)?;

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
