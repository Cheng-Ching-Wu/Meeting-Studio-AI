//! The mini window: a small always-on-top window that stands in for the main
//! window while a recording or background jobs run. The main window stays in
//! the taskbar, minimized; restoring it closes the mini window.
//!
//! The page itself is the same frontend (it checks its window label). It
//! fits the window to its content with `mini_window_fit`, keeping the bottom
//! edge in place, since the window sits in the bottom-right corner.

use std::sync::Mutex;

use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Runtime, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window, WindowEvent,
};

use crate::db::settings;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub const LABEL: &str = "mini";
const MAIN: &str = "main";
/// Logical px; the page is laid out for this width.
const WIDTH: f64 = 340.0;
/// Until the page reports its height.
const INITIAL_HEIGHT: f64 = 140.0;
const MIN_HEIGHT: f64 = 60.0;
const MAX_HEIGHT: f64 = 480.0;
/// Logical px between the window and the work area's edges.
const MARGIN: f64 = 16.0;
/// Setting: show the mini window when the main window is minimized while
/// something runs (default on).
pub const AUTO_KEY: &str = "window.mini_on_minimize";

/// Where the user last dragged the mini window, for the next time it opens.
#[derive(Default)]
pub struct Placement(Mutex<Option<PhysicalPosition<i32>>>);

fn internal(e: tauri::Error) -> AppError {
    AppError::Internal(format!("精簡視窗操作失敗：{e}"))
}

/// Opens the mini window (or brings it back), at the last position or the
/// bottom-right corner of the main window's monitor.
fn open<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(LABEL) {
        w.show()?;
        return Ok(());
    }
    let w = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("Meeting Studio AI")
        .inner_size(WIDTH, INITIAL_HEIGHT)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .theme(Some(tauri::Theme::Dark))
        .visible(false)
        .build()?;
    place(app, &w)?;
    w.show()?;
    Ok(())
}

fn place<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>) -> tauri::Result<()> {
    let saved = *app.state::<Placement>().0.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(pos) = saved {
        // Only where a monitor still is (a screen may have been unplugged).
        let on_screen = app.available_monitors()?.iter().any(|m| {
            let (p, s) = (m.position(), m.size());
            pos.x >= p.x && pos.y >= p.y && pos.x < p.x + s.width as i32 && pos.y < p.y + s.height as i32
        });
        if on_screen {
            return w.set_position(pos);
        }
    }
    let monitor = match app.get_webview_window(MAIN).and_then(|m| m.current_monitor().ok().flatten()) {
        Some(m) => Some(m),
        None => w.primary_monitor()?,
    };
    let Some(monitor) = monitor else { return Ok(()) };
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let size = w.outer_size()?;
    let margin = (MARGIN * scale).round() as i32;
    let x = area.position.x + area.size.width as i32 - size.width as i32 - margin;
    let y = area.position.y + area.size.height as i32 - size.height as i32 - margin;
    w.set_position(PhysicalPosition::new(x, y))
}

fn close_mini<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.close();
    }
}

fn restore_main<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if let Some(main) = app.get_webview_window(MAIN) {
        main.unminimize()?;
        main.show()?;
        main.set_focus()?;
    }
    Ok(())
}

/// Something runs that the mini window can show.
fn has_activity(state: &AppState) -> bool {
    state.recording.is_active() || state.jobs.has_active().unwrap_or(false)
}

fn auto_enabled(state: &AppState) -> bool {
    !matches!(state.db.with(|c| settings::get(c, AUTO_KEY)), Ok(Some(serde_json::Value::Bool(false))))
}

/// Window events of the main and the mini window (from `on_window_event`).
pub fn on_window_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    let app = window.app_handle();
    match (window.label(), event) {
        (MAIN, WindowEvent::Resized(_)) => {
            if window.is_minimized().unwrap_or(false) {
                let wanted = app.try_state::<AppState>().is_some_and(|s| auto_enabled(&s) && has_activity(&s));
                if wanted && app.get_webview_window(LABEL).is_none() {
                    // Not from inside the event loop's callback: building a
                    // webview here can deadlock on Windows.
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = open(&app) {
                            tracing::warn!("mini window did not open: {e}");
                        }
                    });
                }
            } else if window.is_visible().unwrap_or(false) {
                // The main window is back (taskbar, Alt+Tab): it takes over.
                close_mini(app);
            }
        }
        (MAIN, WindowEvent::Destroyed) => close_mini(app),
        (LABEL, WindowEvent::Moved(pos)) => {
            *app.state::<Placement>().0.lock().unwrap_or_else(|p| p.into_inner()) = Some(*pos);
        }
        _ => {}
    }
}

/// "縮小為精簡視窗": open the mini window and minimize the main one.
#[tauri::command]
pub async fn mini_window_show<R: Runtime>(app: AppHandle<R>) -> AppResult<()> {
    open(&app).map_err(internal)?;
    if let Some(main) = app.get_webview_window(MAIN) {
        main.minimize().map_err(internal)?;
    }
    Ok(())
}

/// Back to the main window, optionally on `route` (a router path such as
/// `/recording`), which the main window navigates to.
#[tauri::command]
pub async fn mini_window_expand<R: Runtime>(app: AppHandle<R>, route: Option<String>) -> AppResult<()> {
    restore_main(&app).map_err(internal)?;
    if let Some(route) = route.filter(|r| r.starts_with('/')) {
        let _ = app.emit_to(MAIN, "mini://navigate", route);
    }
    close_mini(&app);
    Ok(())
}

/// Closes the mini window; with `restore_main`, brings the main window back.
#[tauri::command]
pub async fn mini_window_close<R: Runtime>(app: AppHandle<R>, restore_main: bool) -> AppResult<()> {
    if restore_main {
        self::restore_main(&app).map_err(internal)?;
    }
    close_mini(&app);
    Ok(())
}

/// Sets the mini window's content height (logical px), keeping its bottom edge.
#[tauri::command]
pub async fn mini_window_fit<R: Runtime>(app: AppHandle<R>, height: f64) -> AppResult<()> {
    let Some(w) = app.get_webview_window(LABEL) else { return Ok(()) };
    if !height.is_finite() {
        return Err(AppError::InvalidInput("高度無效".into()));
    }
    let height = height.clamp(MIN_HEIGHT, MAX_HEIGHT);
    let scale = w.scale_factor().map_err(internal)?;
    let before = w.inner_size().map_err(internal)?.height as i32;
    let after = (height * scale).round() as i32;
    if before == after {
        return Ok(());
    }
    let pos = w.outer_position().map_err(internal)?;
    w.set_size(LogicalSize::new(WIDTH, height)).map_err(internal)?;
    w.set_position(PhysicalPosition::new(pos.x, pos.y - (after - before))).map_err(internal)?;
    Ok(())
}
