//! Only one OpenGlow runs at a time: the first one owns a D-Bus name, later
//! ones ask it to show its window and exit.

use crate::AppEvent;
use async_channel::Sender;
use std::sync::mpsc;
use zbus::fdo::{RequestNameFlags, RequestNameReply};

// Name, path and interface are the ones OpenGlow 0.1 used, so old and new
// versions never run side by side and fight over the strip.
const NAME: &str = "dev.openglow.app.SingleInstance";
const PATH: &str = "/dev/openglow/app/SingleInstance";
const INTERFACE: &str = "org.SingleInstance.DBus";

struct Instance(Sender<AppEvent>);

#[zbus::interface(name = "org.SingleInstance.DBus")]
impl Instance {
    fn execute_callback(&self, _argv: Vec<String>, _cwd: String) {
        let _ = self.0.try_send(AppEvent::Show);
    }
}

/// Returns false when another OpenGlow is already running (it has been asked
/// to show its window). Without a session bus the app simply starts.
pub fn acquire(events: Sender<AppEvent>) -> bool {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("openglow-instance".into())
        .spawn(move || {
            zbus::block_on(async {
                match claim(events).await {
                    Ok(Some(_connection)) => {
                        let _ = tx.send(true);
                        std::future::pending::<()>().await; // keeps the name and serves calls
                    }
                    Ok(None) => {
                        let _ = tx.send(false);
                    }
                    Err(e) => {
                        log::warn!("single-instance check unavailable: {e}");
                        let _ = tx.send(true);
                    }
                }
            });
        });
    spawned.is_err() || rx.recv().unwrap_or(true)
}

async fn claim(events: Sender<AppEvent>) -> zbus::Result<Option<zbus::Connection>> {
    let connection = zbus::Connection::session().await?;
    connection
        .object_server()
        .at(PATH, Instance(events))
        .await?;
    match connection
        .request_name_with_flags(NAME, RequestNameFlags::DO_NOT_QUEUE)
        .await
    {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Ok(Some(connection)),
        Ok(_) | Err(zbus::Error::NameTaken) => {
            let args = (std::env::args().collect::<Vec<_>>(), String::new());
            connection
                .call_method(Some(NAME), PATH, Some(INTERFACE), "ExecuteCallback", &args)
                .await?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
