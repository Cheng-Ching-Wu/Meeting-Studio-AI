//! File logging. Policy (docs/ARCHITECTURE.md, "隱私"): logs never contain credentials or
//! transcript / summary text; only ids, stages, timings and error codes.

use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

pub fn init(logs_dir: &Path) -> Option<WorkerGuard> {
    let appender = tracing_appender::rolling::daily(logs_dir, "meeting-studio.log");
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_env("MEETING_STUDIO_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let file_layer = fmt::layer().with_writer(writer).with_ansi(false).with_target(true);
    let console = cfg!(debug_assertions).then(|| fmt::layer().with_target(false));
    tracing_subscriber::registry().with(filter).with(file_layer).with(console).try_init().ok()?;
    Some(guard)
}
