//! Worker thread: portal negotiation, then the PipeWire stream.

use super::downscale::{Downscaler, Order};
use super::monitors::{self, Output};
use super::tokens::TokenStore;
use super::{Ended, PortalState, Refusal, Shared};
use crate::WrongScreen;
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::zbus::block_on;
use ashpd::desktop::{PersistMode, ResponseError, Session};
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub struct Config {
    /// Key for the restore token ("" = primary monitor).
    pub key: String,
    pub monitor: Option<String>,
    pub tokens: TokenStore,
    pub min_width: usize,
    pub max_fps: u32,
    /// Generation of the portal request (see `PortalState`).
    pub generation: u64,
}

struct Opened {
    session: Session<Screencast>,
    node_id: u32,
    fd: OwnedFd,
}

enum PortalFailure {
    Declined,
    /// The user picked another screen than the one set in OpenGlow.
    WrongScreen(WrongScreen),
    Other(String),
}

impl PortalFailure {
    /// Set when asking again would only show the same picker again.
    fn refusal(&self) -> Option<Refusal> {
        match self {
            PortalFailure::Declined => Some(Refusal::Declined),
            PortalFailure::WrongScreen(w) => Some(Refusal::WrongScreen(w.clone())),
            PortalFailure::Other(_) => None,
        }
    }
}

impl From<ashpd::Error> for PortalFailure {
    fn from(e: ashpd::Error) -> Self {
        match e {
            ashpd::Error::Response(ResponseError::Cancelled) => PortalFailure::Declined,
            e => PortalFailure::Other(format!("screen sharing portal: {e}")),
        }
    }
}

pub fn run(config: Config, shared: Arc<Shared>, quit_rx: pw::channel::Receiver<()>, portal: PortalState) {
    let opened = block_on(open_portal(&config, &portal));
    portal.finish(config.generation, &config.key, opened.as_ref().err().and_then(PortalFailure::refusal));
    if !portal.is_current(config.generation) {
        // Given up on (timeout or "choose screen again"); a newer request took over.
        if let Ok(o) = opened {
            let _ = block_on(o.session.close());
        }
        return;
    }
    let opened = match opened {
        Ok(o) => o,
        Err(PortalFailure::Declined) => {
            log::info!("screen sharing was declined");
            shared.end(Ended::Failed(Refusal::Declined.message()));
            return;
        }
        Err(PortalFailure::WrongScreen(w)) => {
            log::warn!("{w}");
            shared.end(Ended::Failed(w.to_string()));
            return;
        }
        Err(PortalFailure::Other(e)) => {
            log::warn!("{e}");
            shared.end(Ended::Failed(e));
            return;
        }
    };

    if !shared.stop.load(Ordering::SeqCst)
        && let Err(e) = stream(opened.node_id, opened.fd, &config, &shared, quit_rx)
    {
        log::warn!("PipeWire: {e}");
        shared.end(Ended::Lost(format!("PipeWire: {e}")));
    }
    let _ = block_on(opened.session.close());
    log::info!("screen capture stopped");
}

async fn open_portal(config: &Config, portal: &PortalState) -> Result<Opened, PortalFailure> {
    let proxy = Screencast::new().await?;
    let session = proxy.create_session(Default::default()).await?;
    let token = config.tokens.get(&config.key);
    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::HIDDEN)
                .set_sources(SourceType::MONITOR)
                .set_multiple(false)
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(token.as_deref()),
        )
        .await?
        .response()?;
    let streams = proxy.start(&session, None, Default::default()).await?.response()?;
    if !portal.is_current(config.generation) {
        let _ = session.close().await;
        return Err(PortalFailure::Other("abandoned".into()));
    }
    // Tokens are single use: always store the new one (or forget the old one).
    config.tokens.set(&config.key, streams.restore_token());
    let stream = streams
        .streams()
        .first()
        .cloned()
        .ok_or_else(|| PortalFailure::Other("the portal returned no screen".into()))?;
    let outputs = monitors::outputs();
    if let Err(wrong) = check_choice(&outputs, config.monitor.as_deref(), stream.position(), stream.size()) {
        let _ = session.close().await;
        return Err(wrong_choice(&config.tokens, &config.key, wrong, token.is_some(), streams.restore_token()));
    }
    let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await?;
    log::info!("screen sharing started (PipeWire node {})", stream.pipe_wire_node_id());
    Ok(Opened { session, node_id: stream.pipe_wire_node_id(), fd })
}

/// The portal lets the user pick any screen. Refuse a pick that is clearly
/// another screen than the one chosen in OpenGlow (matched on position and size).
fn check_choice(
    outputs: &[Output],
    monitor: Option<&str>,
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
) -> Result<(), WrongScreen> {
    let (Some((x, y)), Some((w, h))) = (position, size) else { return Ok(()) };
    let picked = outputs.iter().find(|o| o.x == x && o.y == y && o.width as i32 == w && o.height as i32 == h);
    let wanted = match monitor {
        Some(name) => outputs.iter().find(|o| o.name == name),
        None => outputs.iter().find(|o| o.primary),
    };
    match (picked, wanted) {
        (Some(p), Some(want)) if p.name != want.name => {
            Err(WrongScreen { picked: p.name.clone(), wanted: want.name.clone() })
        }
        (Some(p), _) => {
            log::info!("capturing {}", p.name);
            Ok(())
        }
        _ => {
            log::info!("capturing the screen at {x},{y} ({w}×{h})");
            Ok(())
        }
    }
}

/// What to do after another screen than the chosen one was shared.
fn wrong_choice(
    tokens: &TokenStore,
    key: &str,
    wrong: WrongScreen,
    restored: bool,
    token: Option<&str>,
) -> PortalFailure {
    // Forget the token, or the wrong screen would be restored every time.
    tokens.set(key, None);
    if restored {
        // Restored without a picker, e.g. after the screens were rearranged:
        // let the user choose once.
        return PortalFailure::Other(wrong.to_string());
    }
    // Should the user switch to the picked screen, no second picker is needed.
    if token.is_some() {
        tokens.set(&wrong.picked, token);
    }
    PortalFailure::WrongScreen(wrong)
}

struct StreamData {
    format: spa::param::video::VideoInfoRaw,
    scaler: Downscaler,
    out: Vec<u8>,
    min_width: usize,
    interval: Duration,
    last: Option<Instant>,
    shared: Arc<Shared>,
    mainloop: pw::main_loop::MainLoopRc,
}

fn stream(
    node_id: u32,
    fd: OwnedFd,
    config: &Config,
    shared: &Arc<Shared>,
    quit_rx: pw::channel::Receiver<()>,
) -> Result<(), pw::Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_fd_rc(fd, None)?;

    let ml = mainloop.clone();
    let _quit = quit_rx.attach(mainloop.loop_(), move |()| ml.quit());

    let stream = pw::stream::StreamBox::new(
        &core,
        "openglow-capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;

    let data = StreamData {
        format: Default::default(),
        scaler: Downscaler::default(),
        out: Vec::new(),
        min_width: config.min_width,
        interval: Duration::from_secs_f64(1.0 / config.max_fps as f64),
        last: None,
        shared: shared.clone(),
        mainloop: mainloop.clone(),
    };

    let _listener = stream
        .add_local_listener_with_user_data(data)
        .state_changed(|_, d, _old, new| match new {
            pw::stream::StreamState::Error(e) => {
                d.shared.end(Ended::Lost(format!("screen sharing stream failed: {e}")));
                d.mainloop.quit();
            }
            pw::stream::StreamState::Unconnected => {
                d.shared.end(Ended::Lost("screen sharing stopped".into()));
                d.mainloop.quit();
            }
            _ => {}
        })
        .param_changed(|_, d, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) = spa::param::format_utils::parse_format(param) else { return };
            if media_type != spa::param::format::MediaType::Video
                || media_subtype != spa::param::format::MediaSubtype::Raw
            {
                return;
            }
            if d.format.parse(param).is_ok() {
                let size = d.format.size();
                log::info!("screen stream: {:?} {}×{}", d.format.format(), size.width, size.height);
            }
        })
        .process(|stream, d| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            if d.last.is_some_and(|t| t.elapsed() < d.interval) {
                return; // more frames than we need: hand the buffer straight back
            }
            let order = match d.format.format() {
                spa::param::video::VideoFormat::BGRx | spa::param::video::VideoFormat::BGRA => Order::Bgr,
                spa::param::video::VideoFormat::RGBx | spa::param::video::VideoFormat::RGBA => Order::Rgb,
                _ => return,
            };
            let size = d.format.size();
            let (width, height) = (size.width as usize, size.height as usize);
            let datas = buffer.datas_mut();
            let Some(plane) = datas.first_mut() else { return };
            let chunk = plane.chunk();
            if chunk.size() == 0 || chunk.flags().contains(spa::buffer::ChunkFlags::CORRUPTED) {
                return; // cursor-only update or a frame the compositor marked invalid
            }
            let offset = chunk.offset() as usize;
            let len = chunk.size() as usize;
            let stride = if chunk.stride() > 0 { chunk.stride() as usize } else { width * 4 };
            let Some(bytes) = plane.data() else { return };
            let Some(bytes) = bytes.get(offset..(offset + len).min(bytes.len())) else { return };
            if let Some((w, h)) = d.scaler.run(bytes, width, height, stride, order, d.min_width, &mut d.out) {
                d.shared.publish(w, h, &d.out);
                d.last = Some(Instant::now());
            }
        })
        .register()?;

    let format = format_pod(config.max_fps);
    let mut params = [spa::pod::Pod::from_bytes(&format).expect("valid format pod")];
    stream.connect(
        spa::utils::Direction::Input,
        Some(node_id),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;

    mainloop.run();
    let _ = stream.disconnect();
    Ok(())
}

/// Raw 8-bit RGB formats in shared memory. No DMA-BUF modifiers are offered, so
/// the compositor sends memfd buffers we can read directly.
fn format_pod(max_fps: u32) -> Vec<u8> {
    use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
    use spa::param::video::VideoFormat;
    let obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle { width: 2560, height: 1440 },
            spa::utils::Rectangle { width: 1, height: 1 },
            spa::utils::Rectangle { width: 16384, height: 16384 }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 1000, denom: 1 }
        ),
        // Ask the compositor not to produce (and copy) more frames than we use.
        spa::pod::property!(
            FormatProperties::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: max_fps, denom: 1 },
            spa::utils::Fraction { num: 1, denom: 1 },
            spa::utils::Fraction { num: max_fps, denom: 1 }
        ),
    );
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(obj))
        .expect("serialize format pod")
        .0
        .into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, x: i32, primary: bool) -> Output {
        Output { name: name.into(), x, y: 0, width: 2560, height: 1440, primary, hdr: false }
    }

    fn wrong() -> WrongScreen {
        WrongScreen { picked: "DP-2".into(), wanted: "DP-1".into() }
    }

    fn tokens(test: &str) -> TokenStore {
        let dir = std::env::temp_dir().join(format!("openglow-choice-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        TokenStore::new(Some(dir))
    }

    #[test]
    fn sharing_another_screen_than_the_chosen_one_is_noticed() {
        let outputs = [output("DP-1", 2560, true), output("DP-2", 0, false)];
        let (left, right, size) = (Some((0, 0)), Some((2560, 0)), Some((2560, 1440)));
        assert_eq!(check_choice(&outputs, None, left, size), Err(wrong()));
        assert_eq!(check_choice(&outputs, None, right, size), Ok(()));
        assert_eq!(check_choice(&outputs, Some("DP-2"), left, size), Ok(()));
        // Portals that don't say which screen it is get the benefit of the doubt.
        assert_eq!(check_choice(&outputs, None, None, None), Ok(()));
    }

    #[test]
    fn a_wrong_pick_is_kept_for_the_screen_that_was_picked() {
        let tokens = tokens("kept");
        tokens.set("", Some("new"));
        let failure = wrong_choice(&tokens, "", wrong(), false, Some("new"));
        assert_eq!(failure.refusal(), Some(Refusal::WrongScreen(wrong())));
        assert_eq!(tokens.get(""), None);
        // Switching to that screen needs no second picker.
        assert_eq!(tokens.get("DP-2").as_deref(), Some("new"));
    }

    #[test]
    fn a_remembered_screen_that_became_wrong_is_asked_for_again() {
        let tokens = tokens("stale");
        tokens.set("", Some("new"));
        // The user saw no picker, so this is no refusal: show it once.
        assert_eq!(wrong_choice(&tokens, "", wrong(), true, Some("new")).refusal(), None);
        assert_eq!(tokens.get(""), None);
    }
}
