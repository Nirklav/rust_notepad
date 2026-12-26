use std::sync::mpsc;

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::tasks::{UiHandle, UiKey, UiPriority};

const SHOW_WINDOW_KEY: UiKey = UiKey::Static("ipc.show_window");

#[derive(Serialize, Deserialize, Debug)]
pub enum IpcCommand {
    ShowWindow,
}

pub trait IpcTarget: 'static {
    fn show_window(&mut self, ctx: &egui::Context, acknowledge: mpsc::Sender<()>);
}

impl IpcCommand {
    pub fn execute<A: IpcTarget>(self, ui: &UiHandle<A>, acknowledge: mpsc::Sender<()>) {
        match self {
            IpcCommand::ShowWindow => {
                ui.post_coalesced(UiPriority::Low, SHOW_WINDOW_KEY, move |app, ctx| {
                    app.show_window(ctx, acknowledge);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{drain_ui_queue, ui_channel, HasTaskRunner, TaskRunner};

    struct TestTarget {
        runner: TaskRunner<Self>,
        activations: usize,
        exiting: bool,
    }

    impl HasTaskRunner for TestTarget {
        type Resource = ();

        fn task_runner_mut(&mut self) -> &mut TaskRunner<Self> {
            &mut self.runner
        }
    }

    impl IpcTarget for TestTarget {
        fn show_window(&mut self, _ctx: &egui::Context, acknowledge: mpsc::Sender<()>) {
            if !self.exiting {
                self.activations += 1;
                let _ = acknowledge.send(());
            }
        }
    }

    #[test]
    fn activation_survives_until_the_main_window_is_attached() {
        let (handle, queue) = ui_channel::<TestTarget>();
        let mut target = TestTarget {
            runner: TaskRunner::new(queue),
            activations: 0,
            exiting: false,
        };

        let (old, expired) = mpsc::channel();
        IpcCommand::ShowWindow.execute(&handle, old);

        let (acknowledge, acknowledged) = mpsc::channel();
        IpcCommand::ShowWindow.execute(&handle, acknowledge);

        assert_eq!(expired.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(acknowledged.try_recv(), Err(mpsc::TryRecvError::Empty));

        let ctx = egui::Context::default();
        handle.attach(ctx.clone());
        drain_ui_queue(&mut target, &ctx);

        assert_eq!(target.activations, 1);
        assert_eq!(acknowledged.try_recv(), Ok(()));
    }

    #[test]
    fn show_window_runs_after_normal_priority_actions_in_same_frame() {
        let (handle, queue) = ui_channel::<TestTarget>();
        let mut target = TestTarget {
            runner: TaskRunner::new(queue),
            activations: 0,
            exiting: false,
        };

        let (acknowledge, acknowledged) = mpsc::channel();
        IpcCommand::ShowWindow.execute(&handle, acknowledge);
        handle.post(|app, _| {
            app.exiting = true;
        });

        let ctx = egui::Context::default();
        drain_ui_queue(&mut target, &ctx);

        assert_eq!(target.activations, 0);
        assert_eq!(
            acknowledged.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        );
    }
}
