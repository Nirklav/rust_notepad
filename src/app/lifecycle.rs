#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum ExitState {
    #[default]
    None,
    Waiting {
        auto_save: bool,
        auto_backup: bool,
    },
    Force,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RestoreOutcome {
    Published,
    Failed,
    RollbackFailed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ExitTransition {
    AlreadyExiting,
    ConfirmRecoveryExit,
    StartAutoSaveExit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct AppLifecycle {
    restoring: bool,
    recovery_required: bool,
    exit: ExitState,
}

impl AppLifecycle {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn editing_blocked(&self) -> bool {
        self.restoring || self.is_exiting()
    }

    pub(super) fn is_exiting(&self) -> bool {
        self.exit != ExitState::None
    }

    pub(super) fn is_force_exiting(&self) -> bool {
        self.exit == ExitState::Force
    }

    pub(super) fn allows_restore_continue(&self) -> bool {
        self.restoring && !self.is_exiting()
    }

    pub(super) fn can_exit_now(&self, has_important_tasks: bool, has_exit_confirm: bool) -> bool {
        self.is_exiting() && !has_important_tasks && !has_exit_confirm
    }

    pub(super) fn allows_ipc_activate(
        &self,
        has_important_tasks: bool,
        has_exit_confirm: bool,
    ) -> bool {
        !self.can_exit_now(has_important_tasks, has_exit_confirm) && !self.is_force_exiting()
    }

    pub(super) fn allows_save_prepare(
        &self,
        has_exit_confirm: bool,
        user_initiated: bool,
    ) -> bool {
        let auto_save_allowed = user_initiated
            || !matches!(self.exit, ExitState::Waiting { auto_save: false, .. });
        !has_exit_confirm
            && (user_initiated || !self.recovery_required)
            && auto_save_allowed
            && !self.is_force_exiting()
            && (!self.restoring || matches!(self.exit, ExitState::Waiting { .. }))
    }

    pub(super) fn allows_upload_prepare(&self, has_exit_confirm: bool) -> bool {
        !has_exit_confirm
            && !self.recovery_required
            && !self.is_force_exiting()
            && !matches!(
                self.exit,
                ExitState::Waiting {
                    auto_backup: false,
                    ..
                }
            )
            && !self.restoring
    }

    pub(super) fn begin_restore(&mut self) -> bool {
        if self.editing_blocked() {
            return false;
        }
        self.restoring = true;
        true
    }

    pub(super) fn finish_restore(&mut self, outcome: RestoreOutcome) {
        self.restoring = false;
        match outcome {
            RestoreOutcome::Published => {
                self.recovery_required = false;
                if let ExitState::Waiting { auto_save, .. } = &mut self.exit {
                    *auto_save = false;
                }
            }
            RestoreOutcome::Failed => (),
            RestoreOutcome::RollbackFailed => {
                self.recovery_required = true;
                if matches!(self.exit, ExitState::Waiting { .. }) {
                    self.exit = ExitState::None;
                }
            }
        }
    }

    pub(super) fn acknowledge_recovery(&mut self) {
        self.recovery_required = false;
    }

    pub(super) fn request_exit(&mut self) -> ExitTransition {
        if self.is_exiting() {
            return ExitTransition::AlreadyExiting;
        }
        if self.recovery_required {
            self.exit = ExitState::Waiting {
                auto_save: false,
                auto_backup: false,
            };
            ExitTransition::ConfirmRecoveryExit
        } else {
            self.exit = ExitState::Waiting {
                auto_save: true,
                auto_backup: true,
            };
            ExitTransition::StartAutoSaveExit
        }
    }

    pub(super) fn confirm_local_exit(&mut self) {
        if let ExitState::Waiting { auto_backup, .. } = &mut self.exit {
            *auto_backup = false;
        }
    }

    pub(super) fn confirm_force_exit(&mut self) {
        if matches!(self.exit, ExitState::Waiting { .. }) {
            self.exit = ExitState::Force;
        }
    }

    pub(super) fn cancel_exit(&mut self) {
        if matches!(self.exit, ExitState::Waiting { .. }) {
            self.exit = ExitState::None;
        }
    }

    pub(super) fn on_ipc_activate(&mut self, has_exit_confirm: bool) {
        if matches!(self.exit, ExitState::Waiting { .. })
            && !self.recovery_required
            && !has_exit_confirm
        {
            self.exit = ExitState::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state_is_normal() {
        let lc = AppLifecycle::new();
        assert!(!lc.editing_blocked());
        assert!(!lc.is_exiting());
        assert!(!lc.is_force_exiting());
        assert!(!lc.allows_restore_continue());
        assert!(!lc.can_exit_now(false, false));
        assert!(lc.allows_ipc_activate(false, false));
        assert!(lc.allows_save_prepare(false, false));
        assert!(lc.allows_save_prepare(false, true));
        assert!(!lc.allows_save_prepare(true, false));
        assert!(!lc.allows_save_prepare(true, true));
        assert!(lc.allows_upload_prepare(false));
        assert!(!lc.allows_upload_prepare(true));
    }

    #[test]
    fn restore_normal_lifecycle() {
        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        assert!(lc.allows_restore_continue());
        assert!(lc.editing_blocked());
        assert!(!lc.is_exiting());
        assert!(!lc.begin_restore());
        assert!(!lc.allows_save_prepare(false, false));
        assert!(!lc.allows_save_prepare(false, true));
        assert!(!lc.allows_upload_prepare(false));

        lc.finish_restore(RestoreOutcome::Published);
        assert!(!lc.editing_blocked());
        assert!(!lc.allows_restore_continue());
        assert!(lc.allows_save_prepare(false, false));
    }

    #[test]
    fn failed_restore_from_recovery_required_preserves_recovery_required() {
        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        lc.finish_restore(RestoreOutcome::RollbackFailed);
        assert!(lc.recovery_required);
        assert!(!lc.allows_save_prepare(false, false));
        assert!(lc.allows_save_prepare(false, true));

        // Retry restore and fail before publishing -> must stay recovery_required.
        assert!(lc.begin_restore());
        assert!(lc.recovery_required);
        assert_eq!(lc.request_exit(), ExitTransition::ConfirmRecoveryExit);
        lc.cancel_exit();
        assert!(lc.restoring);
        assert!(lc.recovery_required);

        lc.finish_restore(RestoreOutcome::Failed);
        assert!(!lc.restoring);
        assert!(lc.recovery_required);
        assert!(!lc.allows_save_prepare(false, false));
        assert!(lc.allows_save_prepare(false, true));
        assert_eq!(lc.request_exit(), ExitTransition::ConfirmRecoveryExit);

        // Successful retry clears recovery_required.
        lc.cancel_exit();
        assert!(lc.begin_restore());
        lc.finish_restore(RestoreOutcome::Published);
        assert!(!lc.recovery_required);
        assert!(lc.allows_save_prepare(false, false));
    }

    #[test]
    fn restore_outcome_during_exiting_preserves_exiting_except_rollback_failure() {
        for outcome in [RestoreOutcome::Published, RestoreOutcome::Failed] {
            let mut lc = AppLifecycle::new();
            assert!(lc.begin_restore());
            assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
            assert!(lc.is_exiting());
            assert!(!lc.allows_restore_continue());
            assert!(lc.allows_save_prepare(false, false));
            assert!(!lc.allows_save_prepare(true, false));
            assert!(!lc.allows_upload_prepare(false));

            lc.finish_restore(outcome);
            assert!(!lc.restoring);
            assert!(lc.is_exiting());
            assert!(lc.allows_upload_prepare(false));
            assert!(!lc.allows_upload_prepare(true));
        }

        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        lc.finish_restore(RestoreOutcome::RollbackFailed);
        assert!(!lc.restoring);
        assert!(lc.recovery_required);
        assert!(!lc.is_exiting());
        assert!(!lc.allows_save_prepare(false, false));
        assert!(lc.allows_save_prepare(false, true));
        assert!(!lc.allows_upload_prepare(false));
    }

    #[test]
    fn canceling_exit_or_ipc_during_restore_keeps_editing_blocked() {
        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);

        lc.on_ipc_activate(false);
        assert!(!lc.is_exiting());
        assert!(lc.restoring);
        assert!(lc.editing_blocked());
        assert!(lc.allows_restore_continue());

        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        lc.cancel_exit();
        assert!(!lc.is_exiting());
        assert!(lc.restoring);
        assert!(lc.editing_blocked());
        assert!(!lc.begin_restore());
    }

    #[test]
    fn recovery_required_exit_cancel_and_acknowledge() {
        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        lc.finish_restore(RestoreOutcome::RollbackFailed);
        assert!(lc.recovery_required);

        assert_eq!(lc.request_exit(), ExitTransition::ConfirmRecoveryExit);
        assert!(lc.is_exiting());
        assert!(lc.editing_blocked());
        assert!(!lc.allows_save_prepare(false, false));
        assert!(!lc.allows_upload_prepare(false));
        assert_eq!(lc.request_exit(), ExitTransition::AlreadyExiting);

        lc.cancel_exit();
        assert!(!lc.is_exiting());
        assert!(lc.recovery_required);
        assert!(!lc.editing_blocked());

        lc.acknowledge_recovery();
        assert!(!lc.recovery_required);
        assert!(lc.allows_save_prepare(false, false));
        assert!(lc.allows_upload_prepare(false));

        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        assert!(lc.allows_save_prepare(false, false));
    }

    #[test]
    fn force_exit_is_terminal_and_blocks_ipc_activation() {
        let mut lc = AppLifecycle::new();
        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        assert!(lc.can_exit_now(false, false));
        assert!(!lc.can_exit_now(true, false));
        assert!(!lc.can_exit_now(false, true));
        assert!(!lc.can_exit_now(true, true));

        lc.confirm_force_exit();
        assert!(lc.is_exiting());
        assert!(lc.is_force_exiting());
        assert!(lc.editing_blocked());
        assert!(lc.can_exit_now(false, false));
        assert!(!lc.can_exit_now(true, false));
        assert!(!lc.can_exit_now(false, true));
        assert!(!lc.can_exit_now(true, true));
        assert!(!lc.allows_save_prepare(false, false));
        assert!(!lc.allows_save_prepare(false, true));
        assert!(!lc.allows_upload_prepare(false));
        assert!(!lc.allows_ipc_activate(true, false));
        assert!(!lc.allows_ipc_activate(false, false));
        assert!(!lc.begin_restore());
        assert_eq!(lc.request_exit(), ExitTransition::AlreadyExiting);

        // Neither cancel_exit nor on_ipc_activate nor rollback failure cancels ForceExiting.
        lc.cancel_exit();
        assert!(lc.is_force_exiting());
        lc.on_ipc_activate(false);
        assert!(lc.is_force_exiting());
        lc.finish_restore(RestoreOutcome::RollbackFailed);
        assert!(lc.is_force_exiting());
    }

    #[test]
    fn confirm_force_exit_and_cancel_exit_noop_when_not_exiting() {
        let mut lc = AppLifecycle::new();
        lc.confirm_force_exit();
        assert!(!lc.is_exiting());
        lc.cancel_exit();
        assert!(!lc.is_exiting());

        assert!(lc.begin_restore());
        lc.confirm_force_exit();
        assert!(!lc.is_exiting());
        lc.cancel_exit();
        assert!(lc.restoring);
    }

    #[test]
    fn ipc_activate_behavior() {
        let mut lc = AppLifecycle::new();
        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        assert!(lc.allows_ipc_activate(true, false));
        assert!(!lc.allows_ipc_activate(false, false));
        lc.on_ipc_activate(false);
        assert!(!lc.is_exiting());

        // Does NOT cancel Exiting when exit confirm dialog is open.
        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        assert!(lc.allows_ipc_activate(false, true));
        lc.on_ipc_activate(true);
        assert!(lc.is_exiting());

        // Does NOT cancel recovery Exiting even without exit confirm.
        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        lc.finish_restore(RestoreOutcome::RollbackFailed);
        assert_eq!(lc.request_exit(), ExitTransition::ConfirmRecoveryExit);
        assert!(lc.allows_ipc_activate(false, true));
        assert!(!lc.allows_ipc_activate(false, false));
        lc.on_ipc_activate(false);
        assert!(lc.is_exiting());
    }

    #[test]
    fn published_restore_during_exit_skips_auto_save_and_clears_recovery() {
        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        assert!(lc.allows_save_prepare(false, false));

        lc.finish_restore(RestoreOutcome::Published);
        assert!(!lc.restoring);
        assert!(lc.is_exiting());
        assert!(!lc.allows_save_prepare(false, false));
        assert!(lc.allows_save_prepare(false, true));

        // Retry from recovery_required while exiting.
        let mut lc = AppLifecycle::new();
        assert!(lc.begin_restore());
        lc.finish_restore(RestoreOutcome::RollbackFailed);
        assert!(lc.begin_restore());
        assert_eq!(lc.request_exit(), ExitTransition::ConfirmRecoveryExit);
        assert!(!lc.allows_save_prepare(false, false));

        lc.finish_restore(RestoreOutcome::Published);
        assert!(!lc.restoring);
        assert!(!lc.recovery_required);
        assert!(lc.is_exiting());
        assert!(!lc.allows_save_prepare(false, false));
        assert!(lc.can_exit_now(false, false));
    }

    #[test]
    fn confirm_local_exit_blocks_upload_but_allows_manual_save() {
        let mut lc = AppLifecycle::new();
        assert_eq!(lc.request_exit(), ExitTransition::StartAutoSaveExit);
        assert!(lc.allows_upload_prepare(false));

        lc.confirm_local_exit();
        assert!(lc.is_exiting());
        assert!(!lc.is_force_exiting());
        assert!(!lc.allows_upload_prepare(false));
        assert!(lc.allows_save_prepare(false, true));

        // Canceling exit restores normal backup allowance.
        lc.cancel_exit();
        assert!(!lc.is_exiting());
        assert!(lc.allows_upload_prepare(false));
    }
}
