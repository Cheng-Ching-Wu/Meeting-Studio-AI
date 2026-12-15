use std::sync::{Arc, RwLock};

use crate::db::Db;
use crate::engine::EngineManager;
use crate::jobs::JobQueue;
use crate::meetings::pipeline::Pipeline;
use crate::models::ModelManager;
use crate::hardware::HardwareReport;
use crate::paths::AppPaths;

pub struct AppState {
    pub paths: AppPaths,
    pub db: Arc<Db>,
    /// Last full detection; refreshed on startup and on demand.
    pub hardware: RwLock<Option<HardwareReport>>,
    pub engine: Arc<EngineManager>,
    /// First-run installation of the engine (installed app).
    pub engine_setup: Arc<crate::engine::setup::EngineSetup>,
    pub models: Arc<ModelManager>,
    pub jobs: Arc<JobQueue>,
    pub summary_previews: Arc<crate::summaries::PreviewCache>,
    /// Also used outside the job queue, to re-recognise one segment.
    pub pipeline: Arc<Pipeline>,
    pub recording: Arc<crate::recording::manager::RecordingManager>,
}
