use std::sync::{mpsc, Arc, Mutex};

use druid::{ExtEventSink, Target};
use serde::{Deserialize, Serialize};

use crate::commands;
use crate::state::app_state::AppState;

#[derive(Serialize, Deserialize, Debug)]
pub enum IpcCommand {
    ShowWindow,
}

impl IpcCommand {
    pub fn execute(
        self,
        activation: &WindowActivation,
        sink: &ExtEventSink,
        acknowledge: mpsc::Sender<()>,
    ) {
        match self {
            IpcCommand::ShowWindow => activation.request(sink, acknowledge),
        }
    }
}

#[derive(Clone, Default)]
pub struct WindowActivation {
    pending: Arc<Mutex<Option<mpsc::Sender<()>>>>,
}

impl WindowActivation {
    fn request(&self, sink: &ExtEventSink, acknowledge: mpsc::Sender<()>) {
        let needs_wake = self
            .pending
            .lock()
            .is_ok_and(|mut pending| pending.replace(acknowledge).is_none());
        if !needs_wake {
            return;
        }

        let command_sink = sink.clone();
        // Before the first idle handle, window_added schedules the pending request. Once
        // the loop is live, submitting on the UI thread makes the wake run after queueing.
        sink.add_idle_callback::<AppState>(move |_| {
            let _ = command_sink.submit_command(commands::SHOW_MAIN_WINDOW, (), Target::Global);
        });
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
    use druid::{widget::Label, AppLauncher, WindowDesc};

    use super::*;

    #[test]
    fn activation_survives_until_the_main_window_has_an_idle_handle() {
        let launcher = AppLauncher::with_window(WindowDesc::new(Label::<AppState>::new("")));
        let sink = launcher.get_external_handle();
        let activation = WindowActivation::default();
        let startup = activation.clone();

        let (old, expired) = mpsc::channel();
        IpcCommand::ShowWindow.execute(&activation, &sink, old);

        let (acknowledge, acknowledged) = mpsc::channel();
        IpcCommand::ShowWindow.execute(&activation, &sink, acknowledge);

        assert!(startup.has_pending());
        assert_eq!(expired.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(acknowledged.try_recv(), Err(mpsc::TryRecvError::Empty));
        startup.take_pending().unwrap().send(()).unwrap();
        assert_eq!(acknowledged.try_recv(), Ok(()));
        assert!(!startup.has_pending());
    }
}
