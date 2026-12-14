//! Runs the real engine from `engine/.venv`. Skipped (passes trivially) when
//! that environment has not been created with `uv sync`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::*;

fn manager() -> Option<(Arc<EngineManager>, Arc<Mutex<Vec<String>>>, tempfile::TempDir)> {
    let dir = tempfile::tempdir().unwrap();
    let launch = Launch::resolve(None, dir.path().join("models"), dir.path().join("meetings"), dir.path().to_path_buf()).ok()?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let listener: Listener = Box::new(move |s: &EngineState| {
        let name = serde_json::to_value(s).unwrap()["state"].as_str().unwrap().to_string();
        sink.lock().unwrap().push(name);
    });
    Some((EngineManager::new(Ok(launch), listener, Some(dir.path().join("probe.json"))), seen, dir))
}

fn code(e: AppError) -> String {
    e.code().to_string()
}

#[test]
fn lifecycle_requests_and_failures() {
    let Some((m, seen, dir)) = manager() else {
        eprintln!("engine/.venv not found; skipping");
        return;
    };
    let noop = &mut |_: &str, _: &serde_json::Value| {};

    // Requests before start are refused, not queued.
    assert_eq!(code(m.request("ping", json!({}), Duration::from_secs(1), noop).unwrap_err()), "ENGINE_NOT_RUNNING");

    let info = m.start().expect("engine starts");
    assert_eq!(info.protocol_version, PROTOCOL_VERSION);
    assert!(matches!(m.state(), EngineState::Ready { .. }));

    let pong = m.request("ping", json!({}), Duration::from_secs(5), noop).unwrap();
    assert_eq!(pong, json!({ "pong": true }));
    assert_eq!(code(m.request("nope", json!({}), Duration::from_secs(5), noop).unwrap_err()), "UNKNOWN_METHOD");

    // A request that outlives its timeout is cancelled; the engine stays usable.
    let err = m.request("probe", json!({}), Duration::from_millis(50), noop).unwrap_err();
    assert_eq!(code(err), "ENGINE_TIMEOUT");
    assert!(m.request("ping", json!({}), Duration::from_secs(5), noop).is_ok());

    // The full probe parses into the typed report and stores it.
    let report = m.probe().expect("probe runs");
    assert!(report.cpu.matmul.ok);
    assert!(report.probed_at.is_some());
    assert!(m.last_probe().is_some());

    // It survives a restart of the app, and the same torch build keeps it.
    let launch = Launch::resolve(None, dir.path().join("models"), dir.path().join("meetings"), dir.path().to_path_buf()).unwrap();
    let again = EngineManager::new(Ok(launch), Box::new(|_: &EngineState| {}), Some(dir.path().join("probe.json")));
    assert_eq!(again.last_probe().map(|p| p.probed_at), Some(report.probed_at.clone()));
    again.start().expect("second engine starts");
    assert!(again.last_probe().is_some(), "same torch build must keep the saved probe");
    again.stop();
    for d in &report.cuda_devices {
        assert!(d.matmul.ok, "CUDA matmul failed on {}", d.name);
    }

    // The process dying is noticed and reported.
    m.lock().proc.as_mut().unwrap().child.kill().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(m.state(), EngineState::Failed { .. }) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(m.state(), EngineState::Failed { .. }));
    assert_eq!(code(m.request("ping", json!({}), Duration::from_secs(1), noop).unwrap_err()), "ENGINE_NOT_RUNNING");

    // Restart recovers; stop is clean.
    m.restart().expect("engine restarts");
    m.stop();
    assert!(matches!(m.state(), EngineState::Stopped));

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, ["starting", "ready", "failed", "stopped", "starting", "ready", "stopped"]);
}

#[test]
fn not_installed_is_reported() {
    let m = EngineManager::new(Err("找不到".into()), Box::new(|_: &EngineState| {}), None);
    assert!(matches!(m.state(), EngineState::NotInstalled { .. }));
    assert_eq!(code(m.start().unwrap_err()), "ENGINE_NOT_INSTALLED");
}
