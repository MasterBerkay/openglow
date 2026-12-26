//! Start at login: an XDG autostart entry on Linux, the `Run` registry key on Windows.

use auto_launch::{AutoLaunch, AutoLaunchBuilder};

/// Passed by the autostart entry: start in the tray without showing the window.
pub const HIDDEN_ARG: &str = "--hidden";

pub struct Autostart(Option<AutoLaunch>);

impl Autostart {
    pub fn new() -> Self {
        let launcher = executable().and_then(|path| {
            let mut builder = AutoLaunchBuilder::new();
            builder
                .set_app_name("OpenGlow")
                .set_app_path(&path)
                .set_args(&[HIDDEN_ARG]);
            #[cfg(windows)]
            builder.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
            builder.build().map_err(|e| e.to_string())
        });
        Self(
            launcher
                .inspect_err(|e| log::warn!("autostart unavailable: {e}"))
                .ok(),
        )
    }

    pub fn is_enabled(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|l| l.is_enabled().unwrap_or(false))
    }

    pub fn set_enabled(&self, enabled: bool) {
        let Some(launcher) = &self.0 else { return };
        let result = if enabled {
            launcher.enable()
        } else {
            launcher.disable()
        };
        if let Err(e) = result {
            log::warn!("could not change autostart: {e}");
        }
    }

    /// The entry stores the executable's path. Rewriting it on every start makes
    /// it follow the app when it moves (e.g. from a dev build to /usr/bin).
    pub fn refresh(&self) {
        if self.is_enabled() {
            self.set_enabled(true);
        }
    }
}

fn executable() -> Result<String, String> {
    // An AppImage runs from a temporary mount; the file itself is in $APPIMAGE.
    if let Ok(path) = std::env::var("APPIMAGE") {
        return Ok(path);
    }
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    path.into_os_string()
        .into_string()
        .map_err(|_| "the executable path is not valid UTF-8".into())
}
