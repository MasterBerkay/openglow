//! Tauri shell: runs the sync engine and exposes it to the web UI.

#[cfg(windows)]
mod power;

use openglow_capture::{MonitorInfo, PlatformCapture};
use openglow_core::engine::{EngineHandle, Status};
use openglow_core::layout::{Layout, Rect};
use openglow_core::Settings;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, WindowEvent};

struct AppState {
    engine: Mutex<EngineHandle>,
    settings: Mutex<Settings>,
    config_path: PathBuf,
}

fn load_settings(path: &PathBuf) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
        .unwrap_or_default()
        .sanitized()
}

fn save_settings(path: &PathBuf, settings: &Settings) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn set_settings(state: State<AppState>, settings: Settings) -> Result<Settings, String> {
    let settings = settings.sanitized();
    save_settings(&state.config_path, &settings)?;
    state.engine.lock().unwrap().update(settings.clone());
    *state.settings.lock().unwrap() = settings.clone();
    Ok(settings)
}

#[tauri::command]
fn reset_settings(state: State<AppState>) -> Result<Settings, String> {
    set_settings(state, Settings::default())
}

#[tauri::command]
fn get_status(state: State<AppState>) -> Status {
    state.engine.lock().unwrap().status()
}

#[tauri::command]
fn get_regions(layout: Layout) -> Vec<Rect> {
    layout.regions()
}

#[tauri::command]
fn list_monitors() -> Vec<MonitorInfo> {
    openglow_capture::list_monitors()
}

#[tauri::command]
fn test_pattern(state: State<AppState>, seconds: f32) {
    state.engine.lock().unwrap().test_pattern(Duration::from_secs_f32(seconds.clamp(0.5, 30.0)));
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn quit(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state.engine.lock().unwrap().stop(); // turns the LEDs off
    }
    app.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let config_path = app.path().app_config_dir()?.join("settings.json");
            let settings = load_settings(&config_path);
            let engine = EngineHandle::spawn(settings.clone(), Box::new(PlatformCapture::default()));
            #[cfg(windows)]
            power::start(engine.controller());
            app.manage(AppState { engine: Mutex::new(engine), settings: Mutex::new(settings), config_path });

            let open = MenuItem::with_id(app, "open", "Open OpenGlow", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit_item])?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip("OpenGlow")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main(app),
                    "quit" => quit(app),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps the sync running in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_settings,
            reset_settings,
            get_status,
            get_regions,
            list_monitors,
            test_pattern,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenGlow");
}
