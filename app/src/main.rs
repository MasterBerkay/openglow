//! OpenGlow: keeps the LED strip in sync from the tray, with a small GPUI window
//! for the settings.

// No console window next to the app in Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod autostart;
mod backend;
#[cfg_attr(windows, path = "instance_windows.rs")]
#[cfg_attr(target_os = "linux", path = "instance_linux.rs")]
mod instance;
#[cfg_attr(windows, path = "power_windows.rs")]
#[cfg_attr(target_os = "linux", path = "power_linux.rs")]
mod power;
mod tray;
mod ui;

use backend::Backend;
use gpui::{App, BorrowAppContext as _, Global, QuitMode};

/// Requests from the tray and from a second launch.
pub enum AppEvent {
    Show,
    Quit,
}

/// Keeps the tray icon alive.
struct Tray(#[allow(dead_code)] tray_icon::TrayIcon);

impl Global for Tray {}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let (events_tx, requests) = async_channel::unbounded();
    if !instance::acquire(events_tx.clone()) {
        return;
    }
    let hidden = std::env::args().any(|arg| arg == autostart::HIDDEN_ARG);

    gpui_platform::application()
        .with_assets(assets::Assets)
        // Closing the window leaves OpenGlow running in the tray.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            ui::init(cx);
            let config_dir = dirs::config_dir()
                .unwrap_or_default()
                .join("dev.openglow.app");
            let events = events_tx.clone();
            let backend = Backend::start(config_dir, move || {
                // OpenGlow may be hidden in the tray: show what went wrong.
                let _ = events.try_send(AppEvent::Show);
            });
            power::start(backend.controller());
            #[cfg(target_os = "linux")]
            power::quit_on_signals(backend.controller(), events_tx.clone());
            cx.set_global(backend);

            match tray::create(events_tx) {
                Ok(tray) => cx.set_global(Tray(tray)),
                Err(e) => log::error!("no tray icon: {e}"),
            }

            cx.spawn(async move |cx| {
                while let Ok(event) = requests.recv().await {
                    cx.update(|cx| match event {
                        AppEvent::Show => ui::show_window(cx),
                        AppEvent::Quit => {
                            cx.update_global::<Backend, _>(|backend, _| backend.shut_down());
                            cx.quit();
                        }
                    });
                }
            })
            .detach();

            if !hidden {
                ui::show_window(cx);
            }
        });
}
