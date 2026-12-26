use crate::error::AppError;
use crate::state::config::Config;
use crate::state::tabs::Tabs;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub tabs: Tabs,
}

impl AppState {
    pub fn load() -> Result<Self, AppError> {
        Ok(AppState {
            config: Config::load()?,
            tabs: Tabs::load()?,
        })
    }
}
