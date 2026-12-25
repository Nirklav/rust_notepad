use crate::error::AppError;
use crate::state::config::Config;
use crate::state::tabs::Tabs;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub tabs: Tabs,
    pub operation_status: &'static str,
    pub editing_blocked: bool,
}

impl AppState {
    pub fn load() -> Result<Self, AppError> {
        Ok(AppState {
            config: Config::load()?,
            tabs: Tabs::load()?,
            operation_status: "",
            editing_blocked: false,
        })
    }

    pub fn add_new_tab(&mut self, name: String, password: Option<String>) -> Result<u64, AppError> {
        self.tabs.ensure_disk_available()?;
        self.tabs.add(name, password)
    }
}
