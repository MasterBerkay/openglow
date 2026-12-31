//! App-wide state: the settings, the sync engine and the settings file.

use crate::autostart::Autostart;
use gpui::{App, BorrowAppContext as _, Global, Task};
use openglow_capture::{PlatformCapture, ScreenSelector, WrongScreen};
use openglow_core::Settings;
use openglow_core::engine::{EngineController, EngineHandle, Status};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Settings are written once changes have paused for this long (e.g. a slider drag).
const SAVE_DELAY: Duration = Duration::from_millis(300);

pub struct Backend {
    engine: EngineHandle,
    settings: Settings,
    settings_path: PathBuf,
    selector: ScreenSelector,
    pub autostart: Autostart,
    pending_save: Option<Task<()>>,
}

impl Global for Backend {}

impl Backend {
    /// Loads the settings and starts syncing. `on_wrong_screen` is called when
    /// the user shares another screen than the one in the settings.
    pub fn start(config_dir: PathBuf, on_wrong_screen: impl Fn() + Send + Sync + 'static) -> Self {
        let settings_path = config_dir.join("settings.json");
        let first_run = !settings_path.exists();
        let settings = load(&settings_path);
        let autostart = Autostart::new();
        if first_run {
            // Start at login by default; the user can switch it off.
            autostart.set_enabled(true);
            if let Err(e) = save(&settings_path, &settings) {
                log::error!("could not save the settings: {e}");
            }
        } else {
            autostart.refresh();
        }
        let capture = PlatformCapture::default().with_state_dir(config_dir);
        let selector = capture.selector();
        selector.on_wrong_screen(on_wrong_screen);
        let engine = EngineHandle::spawn(settings.clone(), Box::new(capture));
        Self {
            engine,
            settings,
            settings_path,
            selector,
            autostart,
            pending_save: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn status(&self) -> Status {
        self.engine.status()
    }

    pub fn controller(&self) -> EngineController {
        self.engine.controller()
    }

    pub fn test_pattern(&self) {
        self.engine.test_pattern(Duration::from_secs(5));
    }

    /// Linux: forgets the remembered screen and shows the screen picker again.
    pub fn reselect_screen(&self) {
        self.selector.reselect();
        self.engine.restart_capture();
    }

    /// The other screen that was shared, while that keeps the strip from
    /// following the screen.
    pub fn wrong_screen(&self) -> Option<WrongScreen> {
        self.selector.wrong_screen()
    }

    /// Writes unsaved settings, turns the LEDs off and stops syncing.
    pub fn shut_down(&mut self) {
        if self.pending_save.take().is_some() {
            self.save_now();
        }
        self.engine.stop();
    }

    fn save_now(&self) {
        if let Err(e) = save(&self.settings_path, &self.settings) {
            log::error!("could not save the settings: {e}");
        }
    }
}

/// Changes the settings: the strip follows at once, the file a moment later.
pub fn update_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let save = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        cx.update(|cx| {
            cx.update_global::<Backend, _>(|backend, _| {
                backend.save_now();
                if let Some(task) = backend.pending_save.take() {
                    task.detach(); // this very task, about to finish
                }
            })
        });
    });
    cx.update_global::<Backend, _>(|backend, _| {
        let mut settings = backend.settings.clone();
        change(&mut settings);
        backend.settings = settings.sanitized();
        backend.engine.update(backend.settings.clone());
        backend.pending_save = Some(save);
    });
}

fn load(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|json| {
            serde_json::from_str::<Settings>(&json)
                .inspect_err(|e| {
                    log::warn!("ignoring unreadable settings in {}: {e}", path.display())
                })
                .ok()
        })
        .unwrap_or_default()
        .sanitized()
}

fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Write next to the file and rename, so a crash never leaves half a file.
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(settings)?)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("openglow-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("settings.json")
    }

    #[test]
    fn settings_survive_a_round_trip() {
        let path = temp_file("round-trip");
        let settings = Settings {
            brightness: 0.4,
            monitor: Some("DP-1".into()),
            ..Settings::default()
        };
        save(&path, &settings).unwrap();
        assert_eq!(load(&path), settings);
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn missing_or_broken_settings_fall_back_to_the_defaults() {
        let path = temp_file("broken");
        assert_eq!(load(&path), Settings::default().sanitized());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load(&path), Settings::default().sanitized());
    }

    #[test]
    fn settings_from_the_tauri_version_still_load() {
        let path = temp_file("tauri");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mode":"static","static_color":{"r":1,"g":2,"b":3},"monitor":null,"fps":60,"saturation":2.0,
                "color_order":"grb","layout":{"edges":[{"side":"top","count":29}],"clockwise":false,"depth":0.2}}"#,
        )
        .unwrap();
        let settings = load(&path);
        assert_eq!(settings.saturation, 2.0);
        assert_eq!(settings.layout.led_count(), 29);
        assert!(!settings.layout.clockwise);
    }
}
