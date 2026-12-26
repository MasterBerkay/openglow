//! Turns the LEDs off when Windows shuts down, sleeps, turns the display off,
//! locks, or starts the screensaver — and back on afterwards.
//!
//! A hidden top-level window (message-only windows don't get broadcasts) runs
//! on its own thread and receives:
//! * `WM_QUERYENDSESSION` / `WM_ENDSESSION` – shutdown, restart, log off
//! * `WM_POWERBROADCAST` – sleep/hibernate and resume, plus display on/off
//!   via `GUID_CONSOLE_DISPLAY_STATE`
//! * `WM_WTSSESSION_CHANGE` – lock / unlock
//! * a 1-second timer that polls whether the screensaver is running

use openglow_core::engine::{Blackout, EngineController};
use std::sync::OnceLock;
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::SetProcessShutdownParameters;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

static ENGINE: OnceLock<EngineController> = OnceLock::new();

const TIMER_SCREENSAVER: usize = 1;
/// Longest we hold up shutdown/sleep to get the "off" frame out.
const OFF_TIMEOUT: Duration = Duration::from_millis(800);

fn engine() -> Option<&'static EngineController> {
    ENGINE.get()
}

fn screensaver_running() -> bool {
    let mut running = BOOL(0);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENSAVERRUNNING,
            0,
            Some(&mut running as *mut BOOL as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && running.as_bool()
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(engine) = engine() else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    match msg {
        WM_QUERYENDSESSION => {
            engine.blackout_and_wait(Blackout::Shutdown, OFF_TIMEOUT);
            return LRESULT(1); // allow the shutdown
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                engine.blackout_and_wait(Blackout::Shutdown, OFF_TIMEOUT);
            }
            return LRESULT(0);
        }
        WM_POWERBROADCAST => {
            match wparam.0 as u32 {
                PBT_APMSUSPEND => {
                    engine.blackout_and_wait(Blackout::Sleep, OFF_TIMEOUT);
                }
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    engine.blackout(Blackout::Sleep, false)
                }
                PBT_POWERSETTINGCHANGE if lparam.0 != 0 => {
                    // SAFETY: for PBT_POWERSETTINGCHANGE lParam points to a POWERBROADCAST_SETTING.
                    let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
                    if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                        // 0 = off, 1 = on, 2 = dimmed (treat dimmed as on).
                        let off = setting.Data[0] == 0;
                        engine.blackout(Blackout::DisplayOff, off);
                    }
                }
                _ => {}
            }
            return LRESULT(1);
        }
        WM_WTSSESSION_CHANGE => {
            match wparam.0 as u32 {
                WTS_SESSION_LOCK => engine.blackout(Blackout::Locked, true),
                WTS_SESSION_UNLOCK => engine.blackout(Blackout::Locked, false),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == TIMER_SCREENSAVER => {
            engine.blackout(Blackout::Screensaver, screensaver_running());
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Starts the watcher thread. Call once.
pub fn start(engine: EngineController) {
    if ENGINE.set(engine).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("openglow-power".into())
        .spawn(|| unsafe {
            // Ask to be notified of shutdown early, before most other applications.
            let _ = SetProcessShutdownParameters(0x3FF, 0);

            let Ok(module) = GetModuleHandleW(None) else {
                return;
            };
            let class = w!("OpenGlowPowerWatcher");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: module.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("OpenGlow power watcher"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module.into()),
                None,
            ) else {
                log::error!("power watcher window could not be created");
                return;
            };

            if let Err(e) = RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            ) {
                log::warn!("display state notifications unavailable: {e}");
            }
            if let Err(e) = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                log::warn!("lock notifications unavailable: {e}");
            }
            SetTimer(Some(hwnd), TIMER_SCREENSAVER, 1000, None);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .expect("spawn power watcher");
}
