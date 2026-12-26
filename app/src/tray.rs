//! Tray icon with "Open OpenGlow" and "Quit".

use crate::AppEvent;
use async_channel::Sender;
use std::sync::Arc;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const OPEN: &str = "open";
const QUIT: &str = "quit";

/// Shows the icon. It disappears when the returned value is dropped.
pub fn create(events: Sender<AppEvent>) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = Menu::new();
    menu.append(&MenuItem::with_id(OPEN, "Open OpenGlow", true, None))?;
    menu.append(&MenuItem::with_id(QUIT, "Quit", true, None))?;

    let tx = events.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let event = if event.id == QUIT {
            AppEvent::Quit
        } else {
            AppEvent::Show
        };
        let _ = tx.try_send(event);
    })));
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = events.try_send(AppEvent::Show);
        }
    }));

    let image = image::load_from_memory(include_bytes!("../icons/64x64.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    let tray = TrayIconBuilder::new()
        .with_id("openglow")
        .with_title("OpenGlow")
        .with_tooltip("OpenGlow")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_icon(Icon::from_rgba(image.into_raw(), width, height)?)
        .build()?;
    Ok(tray)
}
