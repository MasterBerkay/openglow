//! Only one OpenGlow runs at a time: the first one owns a named event, later
//! ones signal it (which shows the window) and exit.

use crate::AppEvent;
use async_channel::Sender;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::w;

/// Returns false when another OpenGlow is already running (it has been asked
/// to show its window).
pub fn acquire(events: Sender<AppEvent>) -> bool {
    let event =
        match unsafe { CreateEventW(None, false, false, w!("Local\\dev.openglow.app.show")) } {
            Ok(event) => event,
            Err(e) => {
                log::warn!("single-instance check unavailable: {e}");
                return true;
            }
        };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            // This process was started by the user, so it may pass on the
            // right to come to the front.
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = SetEvent(event);
        }
        return false;
    }
    // The handle stays open for the life of the process.
    let event = event.0 as usize;
    let spawned = std::thread::Builder::new()
        .name("openglow-instance".into())
        .spawn(move || {
            let event = windows::Win32::Foundation::HANDLE(event as *mut _);
            while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
                if events.try_send(AppEvent::Show).is_err() {
                    break;
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("could not listen for other instances: {e}");
    }
    true
}
