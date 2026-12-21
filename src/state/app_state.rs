use crate::error::AppError;
use crate::state::config::Config;
use crate::state::new_tab::NewTab;
use crate::state::tabs::Tabs;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub new_tab: NewTab,
    pub tabs: Tabs,
    pub operation_status: &'static str,
    pub editing_blocked: bool,
}

impl AppState {
    pub fn load() -> Result<Self, AppError> {
        Ok(AppState {
            config: Config::load()?,
            new_tab: NewTab::new(),
            tabs: Tabs::load()?,
            operation_status: "",
            editing_blocked: false,
        })
    }

    pub fn add_new_clear_tab(&mut self) -> Result<u64, AppError> {
        self.tabs.ensure_disk_available()?;
        let (name, _) = self.new_tab.take();
        self.tabs.add(name, None)
    }

    pub fn add_new_protected_tab(&mut self) -> Result<u64, AppError> {
        self.tabs.ensure_disk_available()?;
        let (name, password) = self.new_tab.take();
        self.tabs.add(name, Some(password))
    }
}
