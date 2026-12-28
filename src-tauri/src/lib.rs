mod audio_export;
mod backup;
mod chatgpt;
mod cloud_asr;
mod cloud_summary;
mod commands;
mod credentials;
mod db;
mod engine;
mod error;
mod export;
mod ffmpeg;
mod hardware;
mod jobs;
mod location;
mod logging;
mod meetings;
mod mini_window;
mod models;
mod ollama;
mod overview;
mod paths;
#[doc(hidden)]
pub mod recording;
mod state;
mod summaries;
mod templates;
mod textnorm;
mod vocabulary;

use std::sync::{Arc, RwLock};

use tauri::{Emitter, Manager, RunEvent};

use crate::engine::{EngineManager, EngineState, Launch};
use crate::paths::AppPaths;
use crate::state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Signed updates from this project's GitHub releases (tauri.conf.json).
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let default_dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&default_dir)?;
            let data_dir = match location::resolve(&default_dir) {
                location::Location::Ready(dir) => dir,
                location::Location::Missing(missing) => {
                    // Never open an empty database in its place: the user would
                    // think everything is gone. The window offers the ways out.
                    if let Some(guard) = logging::init(&default_dir.join("logs")) {
                        app.manage(guard);
                    }
                    tracing::error!(known = missing.is_some(), "data folder not found");
                    app.manage(state::RecoveryState { default_dir, missing });
                    return Ok(());
                }
            };
            // A move prepared before the last restart is finished now, while
            // nothing has the database open. On failure the old folder stays.
            let moved = location::apply_pending_move(&default_dir, &data_dir);
            let data_dir = moved.as_ref().map(|(dir, _)| dir.clone()).unwrap_or(data_dir);
            let paths = AppPaths::new(data_dir);
            paths.ensure()?;
            // The player streams meeting audio through the asset protocol;
            // nothing outside the meetings folder is reachable that way.
            app.asset_protocol_scope().allow_directory(&paths.meetings_dir, true)?;

            // Keep the guard alive for the whole process so buffered logs are flushed.
            if let Some(guard) = logging::init(&paths.logs_dir) {
                app.manage(guard);
            }
            tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting");
            if let Some((_, r)) = &moved {
                tracing::info!(ok = r.ok, "pending move handled");
            }

            // A verified backup staged before the last restart replaces the
            // data now, while nothing has the database open.
            if let Some(r) = backup::apply_pending_restore(&paths) {
                tracing::info!(ok = r.ok, "pending restore handled");
            }
            let db = Arc::new(db::Db::open(&paths.database).map_err(|e| {
                tracing::error!(code = e.code(), "database open failed: {e:?}");
                Box::<dyn std::error::Error>::from(e.to_string())
            })?);
            // A recording still running when the app last stopped (crash,
            // power cut) waits for the user to recover or discard it.
            match db.with(|c| recording::store::interrupt_unfinished(c)) {
                Ok(0) => {}
                Ok(n) => tracing::warn!(sessions = n, "unfinished recordings marked interrupted"),
                Err(e) => tracing::warn!(code = e.code(), "recording startup scan failed: {e}"),
            }
            // Users from before cloud mode keep working locally after an update.
            match db.with(|c| cloud_asr::settle_mode(c)) {
                Ok(true) => tracing::info!("processing mode pinned to local for an existing install"),
                Ok(false) => {}
                Err(e) => tracing::warn!(code = e.code(), "processing mode check failed: {e}"),
            }
            let cloud_mode = db.with(|c| cloud_asr::cloud_selected(c)).unwrap_or(false);
            // Files an earlier delete could not remove (locked at the time).
            let (retry_paths, retry_db) = (paths.clone(), db.clone());
            std::thread::spawn(move || match meetings::manage::retry_pending_deletions(&retry_paths, &retry_db) {
                Ok(0) => {}
                Ok(n) => tracing::info!(files = n, "pending deletions removed"),
                Err(e) => tracing::warn!(code = e.code(), "pending deletions retry failed: {e}"),
            });

            let bundle = app.path().resource_dir().ok().and_then(|r| engine::setup::Bundle::find(&r));
            let engine_root = paths.data_dir.join("engine");
            let launch = Launch::resolve(
                bundle.as_ref().map(|b| engine::setup::installed_python(&engine_root, b)),
                paths.models_dir.clone(),
                paths.meetings_dir.clone(),
                paths.cache_dir.clone(),
            );
            // What setup will launch once it has installed the runtime.
            let installed_launch = Launch {
                python: engine::setup::python_path(&engine_root),
                models_dir: paths.models_dir.clone(),
                meetings_dir: paths.meetings_dir.clone(),
                cache_dir: paths.cache_dir.clone(),
            };
            let handle = app.handle().clone();
            let engine = EngineManager::new(
                launch,
                Box::new(move |s: &EngineState| {
                    let _ = handle.emit("engine://state", s);
                }),
                Some(paths.data_dir.join("probe-report.json")),
            );
            // After a move the environment is rebuilt from the copied uv cache.
            let rebuild_engine = moved.as_ref().is_some_and(|(_, r)| r.ok)
                && bundle.is_some()
                && engine_root.join(engine::setup::MARKER).is_file()
                && !engine::setup::python_path(&engine_root).is_file();
            let handle = app.handle().clone();
            let engine_setup = engine::setup::EngineSetup::new(
                bundle,
                engine_root,
                installed_launch,
                engine.clone(),
                Box::new(move |s: &engine::setup::SetupState| {
                    let _ = handle.emit("engine://setup", s);
                }),
            );
            if rebuild_engine {
                if let Err(e) = engine_setup.start() {
                    tracing::warn!(code = e.code(), "engine rebuild after move did not start: {e}");
                }
            } else if cloud_mode {
                // Cloud mode needs no engine. A local job, a preview or the
                // models page starts it when it is actually used.
                tracing::info!("cloud mode: engine not started at launch");
            } else {
                // Start in the background: the window must not wait for Python.
                // Startup only loads the protocol loop; heavy libraries load on first use.
                let starter = engine.clone();
                std::thread::spawn(move || {
                    if let Err(e) = starter.start() {
                        tracing::warn!(code = e.code(), "engine did not start: {e}");
                    }
                });
            }

            let handle = app.handle().clone();
            let models = models::ModelManager::new(
                paths.models_dir.clone(),
                db.clone(),
                Box::new(move |e: &models::ModelEvent| {
                    let _ = handle.emit("models://event", e);
                }),
            )
            .map_err(|e| Box::<dyn std::error::Error>::from(e.to_string()))?;

            let handle = app.handle().clone();
            let jobs = jobs::JobQueue::new(
                db.clone(),
                Box::new(move |e: &jobs::JobEvent| {
                    let _ = handle.emit("jobs://event", e);
                }),
            )
            .map_err(|e| Box::<dyn std::error::Error>::from(e.to_string()))?;
            jobs.register(jobs::JobKind::ModelDownload, Arc::new(models::DownloadJob(models.clone())));
            jobs.register(
                jobs::JobKind::Export,
                Arc::new(export::ExportJob {
                    db: db.clone(),
                    audio: audio_export::AudioExporter {
                        db: db.clone(),
                        paths: paths.clone(),
                        resource_dir: app.path().resource_dir().ok(),
                    },
                }),
            );
            jobs.register(jobs::JobKind::Backup, Arc::new(backup::BackupJob { paths: paths.clone(), db: db.clone(), default_dir: default_dir.clone() }));
            let summary_previews = Arc::new(summaries::PreviewCache::default());
            jobs.register(jobs::JobKind::Summarize, Arc::new(summaries::SummaryJob(db.clone(), summary_previews.clone())));
            let pipeline = Arc::new(meetings::pipeline::Pipeline {
                db: db.clone(),
                paths: paths.clone(),
                engine: engine.clone(),
                models: models.clone(),
                resource_dir: app.path().resource_dir().ok(),
                cloud: None,
            });
            jobs.register(jobs::JobKind::Transcribe, Arc::new(meetings::pipeline::TranscribeJob(pipeline.clone())));
            jobs.register(
                jobs::JobKind::Import,
                Arc::new(recording::finalize::FinalizeJob {
                    db: db.clone(),
                    paths: paths.clone(),
                    resource_dir: app.path().resource_dir().ok(),
                }),
            );
            jobs.start();

            let handle = app.handle().clone();
            let recording = recording::manager::RecordingManager::new(
                paths.clone(),
                db.clone(),
                jobs.clone(),
                Arc::new(move |name: &str, payload: serde_json::Value| {
                    let _ = handle.emit(name, payload);
                }),
            );

            app.manage(AppState {
                paths,
                default_dir,
                db,
                hardware: RwLock::new(None),
                engine,
                engine_setup,
                models,
                jobs,
                pipeline,
                summary_previews,
                recording,
            });
            Ok(())
        })
        // Closing the window while recording asks first (the page shows the
        // dialog and calls recording_stop_and_exit to quit).
        .manage(mini_window::Placement::default())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                if window.try_state::<AppState>().is_some_and(|s| s.recording.is_active()) {
                    api.prevent_close();
                    // Closed from the taskbar while minimized: show the question.
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                    let _ = window.emit("recording://close-requested", ());
                } else if let Some(mini) = window.app_handle().get_webview_window(mini_window::LABEL) {
                    // The mini window alone would keep the app running.
                    let _ = mini.close();
                }
            }
            mini_window::on_window_event(window, event);
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::open_folder,
            commands::ffmpeg_status,
            commands::hardware_detect,
            commands::hardware_usage,
            commands::settings_get_all,
            commands::settings_set,
            commands::ollama_status,
            commands::ollama_generation_test,
            commands::overview_stats,
            commands::engine_status,
            commands::engine_restart,
            commands::engine_setup_status,
            commands::engine_setup_start,
            commands::engine_setup_cancel,
            commands::engine_probe,
            commands::models_list,
            commands::model_download,
            commands::model_cancel,
            commands::model_delete,
            commands::model_verify,
            commands::model_set_default,
            commands::model_load_test,
            commands::hf_token_status,
            commands::hf_token_set,
            commands::hf_token_delete,
            commands::cloud_asr_status,
            commands::cloud_asr_set_key,
            commands::cloud_asr_test,
            commands::cloud_asr_set_compat,
            commands::meeting_transcribe_locally,
            commands::cloud_asr_delete_key,
            commands::jobs_list,
            commands::job_cancel,
            commands::job_retry,
            commands::job_dismiss,
            commands::jobs_dismiss_finished,
            commands::audio_inspect,
            commands::meeting_import,
            commands::meeting_import_parts,
            commands::meeting_transcribe,
            commands::meetings_list,
            commands::meetings_search,
            commands::tags_list,
            commands::meeting_set_last_tab,
            commands::meeting_update,
            commands::meetings_set_flags,
            commands::meetings_add_tags,
            commands::meeting_duplicate,
            commands::meetings_delete_preview,
            commands::meetings_delete,
            commands::export_templates_list,
            commands::export_template_save,
            commands::export_template_delete,
            commands::export_template_set_default,
            commands::export_template_import,
            commands::export_template_export,
            commands::export_preview,
            commands::export_start,
            commands::export_reveal,
            commands::audio_export_options,
            commands::audio_export_start,
            commands::backup_suggested_name,
            commands::backup_start,
            commands::backup_inspect,
            commands::restore_start,
            commands::restore_state,
            commands::restore_cancel,
            commands::restore_result_take,
            commands::app_restart,
            commands::location_state,
            commands::location_check,
            commands::location_move_start,
            commands::location_move_cancel,
            commands::location_result_take,
            commands::location_delete_previous,
            commands::location_recovery,
            commands::location_recover_use,
            commands::location_recover_default,
            commands::location_recover_retry,
            commands::meeting_get,
            commands::transcript_get,
            commands::chatgpt_accounts,
            commands::chatgpt_sign_in,
            commands::chatgpt_cancel_sign_in,
            commands::chatgpt_select,
            commands::chatgpt_sign_out,
            commands::chatgpt_welcome_seen,
            commands::chatgpt_models,
            commands::chatgpt_clear_usage_limit,
            commands::cloud_models_list,
            commands::cloud_model_save,
            commands::cloud_model_delete,
            commands::cloud_model_test,
            commands::cloud_model_list_choices,
            commands::summary_cloud_preview,
            commands::summary_generate,
            commands::summary_get,
            commands::summary_versions,
            commands::summary_section_edit,
            commands::templates_list,
            commands::template_save,
            commands::template_delete,
            commands::template_set_default,
            commands::template_import,
            commands::template_export,
            commands::template_preview,
            commands::template_preview_get,
            commands::segment_edit,
            commands::meeting_peaks,
            commands::speaker_update,
            commands::speaker_add,
            commands::segment_set_speaker,
            commands::speakers_merge,
            commands::transcript_create_version,
            commands::versions_list,
            commands::transcript_get_version,
            commands::version_restore,
            commands::vocabulary_list,
            commands::vocabulary_save,
            commands::vocabulary_delete,
            commands::vocabulary_import,
            commands::vocabulary_export,
            commands::vocabulary_preview,
            commands::dictionary_preview,
            commands::dictionary_apply,
            commands::segment_retranscribe,
            commands::segment_retranscribe_apply,
            commands::meeting_rediarize,
            commands::segments_replace,
            commands::speaker_remove,
            commands::recording_devices,
            commands::recording_monitor_start,
            commands::recording_monitor_stop,
            commands::recording_start,
            commands::recording_pause,
            commands::recording_resume,
            commands::recording_stop,
            commands::recording_status,
            commands::recording_stop_and_exit,
            commands::recording_pending,
            commands::recording_finalize,
            commands::recording_discard,
            mini_window::mini_window_show,
            mini_window::mini_window_expand,
            mini_window::mini_window_close,
            mini_window::mini_window_fit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                if let Some(state) = app.try_state::<AppState>() {
                    // Close the chunks of a recording still running.
                    state.recording.shutdown();
                    // Running jobs stay "running" and come back as interrupted next time.
                    state.jobs.shutdown();
                    state.engine.stop();
                }
            }
        });
}
