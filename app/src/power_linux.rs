//! Turns the LEDs off when Linux shuts down or suspends, the session locks, or
//! the screensaver starts — and back on afterwards.
//!
//! Listens on D-Bus:
//! * logind `PrepareForSleep` / `PrepareForShutdown` (system bus). A "delay"
//!   inhibitor holds suspend/shutdown back (at most `InhibitDelayMaxSec`, 5 s by
//!   default) until the "off" frame is out; it is released right after.
//! * logind session property `LockedHint` – lock / unlock (KDE, GNOME and most
//!   lockers set it).
//! * `org.freedesktop.ScreenSaver.ActiveChanged` (session bus) – screensaver.
//!
//! A desktop that shuts down from its own menu (KDE, for one) ends the session
//! first, so the app is told to stop with SIGTERM before logind announces
//! anything. [`quit_on_signals`] covers that, and logging out.
//!
//! Display power-off has no portable signal. On KDE the screen only turns off
//! after locking or via the screensaver, which both already turn the LEDs off.

use crate::AppEvent;
use async_channel::Sender;
use async_signal::{Signal, Signals};
use futures_util::StreamExt;
use futures_util::stream::SelectAll;
use openglow_core::engine::{Blackout, EngineController};
use std::time::Duration;
use zbus::{Connection, Proxy};

/// Longest we hold up shutdown/sleep to get the "off" frame out.
const OFF_TIMEOUT: Duration = Duration::from_millis(800);

/// Starts the watcher thread. Call once.
pub fn start(engine: EngineController) {
    let spawned = std::thread::Builder::new()
        .name("openglow-power".into())
        .spawn(move || {
            zbus::block_on(async {
                let (logind, screensaver) =
                    futures_util::join!(watch_logind(&engine), watch_screensaver(&engine));
                if let Err(e) = logind {
                    log::warn!("sleep/shutdown/lock notifications unavailable: {e}");
                }
                if let Err(e) = screensaver {
                    log::warn!("screensaver notifications unavailable: {e}");
                }
            });
        });
    if let Err(e) = spawned {
        log::error!("could not start the power watcher: {e}");
    }
}

/// Turns the LEDs off and quits when the system asks us to stop. Call once.
///
/// The LEDs go off from this thread, so that also works when the UI is busy.
pub fn quit_on_signals(engine: EngineController, events: Sender<AppEvent>) {
    let mut signals = match Signals::new([Signal::Term, Signal::Int, Signal::Hup]) {
        Ok(signals) => signals,
        Err(e) => {
            log::warn!("cannot turn the LEDs off when asked to stop: {e}");
            return;
        }
    };
    let spawned = std::thread::Builder::new()
        .name("openglow-signals".into())
        .spawn(move || {
            zbus::block_on(async {
                while let Some(signal) = signals.next().await {
                    log::info!("asked to stop: {signal:?}");
                    engine.blackout_and_wait(Blackout::Shutdown, OFF_TIMEOUT);
                    let _ = events.try_send(AppEvent::Quit);
                }
            });
        });
    if let Err(e) = spawned {
        log::error!("could not start the signal watcher: {e}");
    }
}

/// What logind tells us.
enum Event {
    Sleep(bool),
    Shutdown(bool),
    Locked(bool),
}

async fn take_inhibitor(manager: &Proxy<'_>) -> Option<zbus::OwnedFd> {
    let args = (
        "sleep:shutdown",
        "OpenGlow",
        "Turning the LED strip off",
        "delay",
    );
    match manager.call::<_, _, zbus::OwnedFd>("Inhibit", &args).await {
        Ok(fd) => Some(fd),
        Err(e) => {
            log::warn!("no sleep/shutdown delay inhibitor: {e}");
            None
        }
    }
}

/// Our logind session (the graphical one when we were started outside of it).
async fn session_proxy(conn: &Connection, manager: &Proxy<'_>) -> Option<Proxy<'static>> {
    let path = match manager
        .call::<_, _, zbus::OwnedObjectPath>("GetSession", &("auto",))
        .await
    {
        Ok(p) => p,
        Err(e) => {
            log::warn!("no logind session, lock detection off: {e}");
            return None;
        }
    };
    Proxy::new_owned(
        conn.clone(),
        "org.freedesktop.login1",
        path,
        "org.freedesktop.login1.Session",
    )
    .await
    .ok()
}

async fn watch_logind(engine: &EngineController) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let manager = Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let sleep = manager.receive_signal("PrepareForSleep").await?;
    let shutdown = manager.receive_signal("PrepareForShutdown").await?;
    let mut inhibitor = take_inhibitor(&manager).await;

    let mut events = SelectAll::new();
    events.push(
        sleep
            .filter_map(async |msg| msg.body().deserialize().ok().map(Event::Sleep))
            .boxed_local(),
    );
    events.push(
        shutdown
            .filter_map(async |msg| msg.body().deserialize().ok().map(Event::Shutdown))
            .boxed_local(),
    );
    let session = session_proxy(&conn, &manager).await;
    if let Some(session) = &session {
        let locked = session.receive_property_changed::<bool>("LockedHint").await;
        events.push(
            locked
                .filter_map(async |change| change.get().await.ok().map(Event::Locked))
                .boxed_local(),
        );
    }

    while let Some(event) = events.next().await {
        match event {
            Event::Sleep(true) => {
                engine.blackout_and_wait(Blackout::Sleep, OFF_TIMEOUT);
                inhibitor = None; // let the suspend go ahead
            }
            Event::Sleep(false) => {
                engine.blackout(Blackout::Sleep, false);
                inhibitor = take_inhibitor(&manager).await;
            }
            Event::Shutdown(true) => {
                engine.blackout_and_wait(Blackout::Shutdown, OFF_TIMEOUT);
                inhibitor = None;
            }
            Event::Shutdown(false) => {
                // The shutdown was cancelled.
                engine.blackout(Blackout::Shutdown, false);
                inhibitor = take_inhibitor(&manager).await;
            }
            Event::Locked(locked) => engine.blackout(Blackout::Locked, locked),
        }
    }
    drop(inhibitor);
    Ok(())
}

async fn watch_screensaver(engine: &EngineController) -> zbus::Result<()> {
    let conn = Connection::session().await?;
    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    )
    .await?;
    let mut changes = proxy.receive_signal("ActiveChanged").await?;
    if let Ok(active) = proxy.call::<_, _, bool>("GetActive", &()).await {
        engine.blackout(Blackout::Screensaver, active);
    }
    while let Some(msg) = changes.next().await {
        if let Ok(active) = msg.body().deserialize::<bool>() {
            engine.blackout(Blackout::Screensaver, active);
        }
    }
    Ok(())
}
