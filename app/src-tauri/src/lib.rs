//! Tauri shell: runs the sync engine and exposes it to the web UI.

#[cfg(windows)]
mod power;
#[cfg(target_os = "linux")]
#[path = "power_linux.rs"]
mod power;

use openglow_capture::{MonitorInfo, PlatformCapture, ScreenSelector};
use openglow_core::engine::{EngineHandle, Status};
use openglow_core::layout::{Layout, Rect};
use openglow_core::Settings;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewWindowBuilder};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

/// Passed by the autostart entry: start in the tray without showing the window.
const HIDDEN_ARG: &str = "--hidden";

struct AppState {
    engine: Mutex<EngineHandle>,
    settings: Mutex<Settings>,
    config_path: PathBuf,
    selector: ScreenSelector,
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
fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let launcher = app.autolaunch();
    if enabled { launcher.enable() } else { launcher.disable() }.map_err(|e| e.to_string())?;
    launcher.is_enabled().map_err(|e| e.to_string())
}

/// "windows", "linux", … – lets the UI word OS-specific labels.
#[tauri::command]
fn get_platform() -> &'static str {
    std::env::consts::OS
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

/// Linux: forget the remembered screen and show the screen sharing picker again.
#[tauri::command]
fn reselect_screen(state: State<AppState>) {
    state.selector.reselect();
    state.engine.lock().unwrap().restart_capture();
}

#[tauri::command]
fn test_pattern(state: State<AppState>, seconds: f32) {
    state.engine.lock().unwrap().test_pattern(Duration::from_secs_f32(seconds.clamp(0.5, 30.0)));
}

/// Shows the window, creating it if needed. The window (and its WebView2
/// processes) only exists while it is open: closing it destroys the webview, so
/// OpenGlow in the tray costs no more than the sync engine itself.
fn show_main(app: &AppHandle) {
    let window = match app.get_webview_window("main") {
        Some(w) => w,
        None => {
            let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") else {
                return;
            };
            match WebviewWindowBuilder::from_config(app, config).and_then(|b| b.build()) {
                Ok(w) => w,
                Err(e) => {
                    log::error!("could not create the window: {e}");
                    return;
                }
            }
        }
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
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
        // Must be the first plugin: a second launch just brings the running app to the front.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![HIDDEN_ARG])))
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let config_path = config_dir.join("settings.json");
            let first_run = !config_path.exists();
            let settings = load_settings(&config_path);
            if first_run {
                // Start at login by default; the user can switch it off in the UI.
                if let Err(e) = app.autolaunch().enable() {
                    log::warn!("could not enable autostart: {e}");
                }
                let _ = save_settings(&config_path, &settings);
            }
            // The XDG autostart entry stores the executable's path. Rewrite it on
            // every start so it follows the app when it moves (e.g. from a dev
            // build to the installed /usr/bin/openglow).
            #[cfg(target_os = "linux")]
            if app.autolaunch().is_enabled().unwrap_or(false) {
                let _ = app.autolaunch().enable();
            }
            let capture = PlatformCapture::default().with_state_dir(config_dir);
            let selector = capture.selector();
            let engine = EngineHandle::spawn(settings.clone(), Box::new(capture));
            #[cfg(any(windows, target_os = "linux"))]
            power::start(engine.controller());
            app.manage(AppState { engine: Mutex::new(engine), settings: Mutex::new(settings), config_path, selector });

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

            // Started at login (autostart): stay in the tray. Otherwise show the window.
            if !std::env::args().any(|a| a == HIDDEN_ARG) {
                show_main(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_settings,
            reset_settings,
            get_status,
            get_regions,
            list_monitors,
            test_pattern,
            get_autostart,
            set_autostart,
            get_platform,
            reselect_screen,
        ])
        .build(tauri::generate_context!())
        .expect("error while building OpenGlow")
        .run(|_app, event| {
            // Closing the last window would end the app; keep the sync running in
            // the tray instead. `code` is set only for an explicit exit (Quit).
            if let RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}
