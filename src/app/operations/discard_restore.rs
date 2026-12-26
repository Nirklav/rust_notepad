use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::PreparedRestore;
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

pub(super) struct DiscardRestoreTask {
    restore: PreparedRestore,
}

impl DiscardRestoreTask {
    pub(super) fn new(restore: PreparedRestore) -> Self {
        Self { restore }
    }
}

impl BackgroundTask<NotepadApp> for DiscardRestoreTask {
    type Input = PreparedRestore;
    type State = ();
    type Progress = ();
    type Output = ();

    fn name(&self) -> &'static str {
        "notepad-restore-discard"
    }

    fn prepare(self, app: &mut NotepadApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
        app.state.operation_status = "Discarding downloaded backup…";
        Some((self.restore, ()))
    }

    fn run(restore: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
        drop(restore);
    }

    fn finish(
        _state: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        _result: Result<Self::Output, TaskError>,
    ) {
        app.clear_operation_flags();
        app.complete_operation(ctx, false);
    }
}
