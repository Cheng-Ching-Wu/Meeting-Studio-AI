use std::sync::RwLock;

use crate::db::Db;
use crate::hardware::HardwareReport;
use crate::paths::AppPaths;

pub struct AppState {
    pub paths: AppPaths,
    pub db: Db,
    /// Last full detection; refreshed on startup and on demand.
    pub hardware: RwLock<Option<HardwareReport>>,
}
