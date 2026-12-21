use std::sync::{mpsc, Arc, Mutex};

use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
pub enum IpcCommand {
    ShowWindow,
}

impl IpcCommand {
    pub fn execute(self, activation: &WindowActivation, acknowledge: mpsc::Sender<()>) {
        match self {
            IpcCommand::ShowWindow => activation.request(acknowledge),
        }
    }
}

#[derive(Clone, Default)]
pub struct WindowActivation {
    pending: Arc<Mutex<Option<mpsc::Sender<()>>>>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
}

impl WindowActivation {
    pub fn attach(&self, ctx: egui::Context) {
        if let Ok(mut slot) = self.egui_ctx.lock() {
            *slot = Some(ctx.clone());
        }
        if self.has_pending() {
            ctx.request_repaint();
        }
    }

    fn request(&self, acknowledge: mpsc::Sender<()>) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.replace(acknowledge);
        }
        if let Ok(slot) = self.egui_ctx.lock() {
            if let Some(ctx) = slot.as_ref() {
                ctx.request_repaint();
            }
        }
    }

    pub fn has_pending(&self) -> bool {
        self.pending.lock().is_ok_and(|pending| pending.is_some())
    }

    pub fn take_pending(&self) -> Option<mpsc::Sender<()>> {
        self.pending.lock().ok()?.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_survives_until_the_main_window_is_attached() {
        let activation = WindowActivation::default();
        let startup = activation.clone();

        let (old, expired) = mpsc::channel();
        IpcCommand::ShowWindow.execute(&activation, old);

        let (acknowledge, acknowledged) = mpsc::channel();
        IpcCommand::ShowWindow.execute(&activation, acknowledge);

        assert!(startup.has_pending());
        assert_eq!(expired.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(acknowledged.try_recv(), Err(mpsc::TryRecvError::Empty));
        startup.take_pending().unwrap().send(()).unwrap();
        assert_eq!(acknowledged.try_recv(), Ok(()));
        assert!(!startup.has_pending());
    }
}
