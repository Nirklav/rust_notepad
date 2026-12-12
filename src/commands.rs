use druid::Selector;

pub const SHOW_BACKUPS: Selector<()> = Selector::new("notepad.show_backups");
pub const SHOW_MAIN_WINDOW: Selector<()> = Selector::new("notepad.show_main_window");
pub const MAKE_BACKUP: Selector<()> = Selector::new("notepad.make_backup");
pub const RESTORE_BACKUP: Selector<()> = Selector::new("notepad.restore_backup");
pub const REQUEST_EXIT: Selector<()> = Selector::new("notepad.request_exit");
