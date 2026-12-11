# OpenGlow

Open-source ambilight for **Robobloq / DX Light / QuikLight** USB LED strips
(USB HID `1A86:FE07`) — a lightweight, fast replacement for the vendor's DX Light app.
Runs on **Windows 10/11** and **Linux** (Wayland).

* **No frame drops in games.** On Windows, screen capture uses DXGI Desktop
  Duplication: the frame stays on the GPU, is downscaled there with mipmaps,
  and only a tiny image (~160×90) is read back. DX Light copies the whole
  desktop through GDI up to ~100 times per second, which is what makes games
  stutter. On Linux, frames come from the compositor through the
  xdg-desktop-portal ScreenCast interface and PipeWire, capped at 60 per second.
* **One colour per LED** instead of one per 16×9 grid cell, averaged in linear
  light, with frame-rate independent smoothing.
* **White stays white.** A strip-wide power budget replaces DX Light's
  per-LED limit that turns white into grey.
* **Letterbox detection** that also works for paused videos and with titles or
  player controls inside the bars, plus an **ambience** mix for dark scenes.
* **HDR aware**: with Windows HDR on, frames are captured as FP16 scRGB and
  tone-mapped against your SDR white level instead of the washed-out 8-bit copy.
  On Linux the compositor already hands over SDR-mapped frames (tested with
  KDE Plasma HDR).
* **LEDs turn off automatically** on shutdown/restart/log off, sleep, display
  off, lock and screensaver, and fade back in afterwards.
* Starts at login (hidden in the tray, can be switched off) and only ever
  runs once: opening it again brings the running window to the front.
* Saturation, gamma, black level, white balance, game/movie presets, static
  colour, tray icon.
* ~10 MB, written in Rust with a [Tauri](https://tauri.app) UI.

Status: works on Windows and on Linux. The Linux version is developed and
tested on CachyOS with KDE Plasma 6 (Wayland); other desktops with a
ScreenCast portal (GNOME, wlroots/Hyprland) should work too.

## Repository layout

| Path | What |
|---|---|
| `crates/openglow-core` | Protocol, HID device, LED layout, colour pipeline, sync engine (platform independent) |
| `crates/openglow-capture` | Screen capture backends (`dxgi.rs` for Windows, `linux/` for PipeWire) |
| `app/` | Tauri app: `src-tauri/` (Rust shell) and `src/` (TypeScript UI) |
| `packaging/linux/` | udev rule, its post-install hook and the desktop entry for the Linux packages |
| `packaging/arch/` | `PKGBUILD` for an Arch / CachyOS package |
| `docs/` | Protocol and DX Light analysis notes |
| `tools/hidtest/` | Small Node.js scripts used to verify the protocol on hardware |

## Building (Windows)

Requirements: [Rust](https://rustup.rs) (stable, MSVC), Node.js 20+, Visual Studio
Build Tools with the C++ workload, and WebView2 (preinstalled on Windows 11).

```bash
cd app
npm install
npm run tauri dev      # development
npm run tauri build    # release build + NSIS installer in target/release/bundle
```

The installer (`target/release/bundle/nsis/OpenGlow_<version>_x64-setup.exe`)
installs per user, without admin rights. Settings live in
`%APPDATA%\dev.openglow.app\settings.json`.

## Building (Linux)

Requirements (Arch / CachyOS names): `rustup` (then `rustup default stable`),
`npm`, `webkit2gtk-4.1`, `libayatana-appindicator`, `pipewire`, `clang`
(PipeWire bindings), `hidapi`/`systemd-libs` (libudev), and a desktop portal
with ScreenCast support (`xdg-desktop-portal-kde`, `-gnome` or `-wlr`).

```bash
cd app
npm install
npm run tauri dev      # development
npm run tauri build    # AppImage + .deb in target/release/bundle
```

On Arch / CachyOS, build a native package instead (binary in `/usr/bin`,
menu entry, icons and the udev rule):

```bash
cd packaging/arch
makepkg -f
sudo pacman -U openglow-*.pkg.tar.zst
```

Without the package, the strip needs a udev rule so that your user may open
`/dev/hidrawN` (the `.deb` installs it; OpenRGB's own rules also cover this strip):

```bash
sudo install -m 644 packaging/linux/70-openglow.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw
```

How it works on Linux:

* **Capture**: the ScreenCast portal shows its screen picker once; pick the
  same screen as the one set in OpenGlow (a different pick is refused and the
  picker shows again). The choice is kept with a restore token in
  `~/.config/dev.openglow.app/screencast-tokens.json` (one per display chosen
  in OpenGlow), and the stream stays open while the LEDs are off. **Choose
  screen again** in the Strip tab forgets the choice and shows the picker.
  Frames arrive as shared memory through PipeWire and are box-filtered to
  ~100 px wide on the CPU; the compositor is asked for at most 60 frames per
  second.
* **LEDs off** on suspend and shutdown (logind `PrepareForSleep` /
  `PrepareForShutdown` with a short delay inhibitor), on lock (logind
  `LockedHint`) and with the screensaver (`org.freedesktop.ScreenSaver`).
* **Autostart** writes `~/.config/autostart/OpenGlow.desktop` (`--hidden`);
  it is refreshed at every start, so it follows the installed executable.
* If OpenRGB also controls your RGB, disable its "Robobloq Monitor Light
  Strip" detector (or leave the strip out of your profiles), otherwise both
  apps write to the strip.
* Settings live in `~/.config/dev.openglow.app/settings.json`.

Known limitations on Linux:

* Wayland with a ScreenCast portal is required (X11 sessions are not supported).
* If the screen is turned off by power management while the session is not
  locked, the LEDs keep the last colours (lock, screensaver, sleep and
  shutdown do turn them off).
* Frames are read back through shared memory; DMA-BUF with GPU downscaling
  (like the Windows path) is not implemented yet.

## Tests

Run the tests and a headless end-to-end check:

```bash
cargo test --workspace
cargo run --release -p openglow-capture --example sync -- 20     # screen → strip
cargo run --release -p openglow-capture --example pattern -- 5   # strip only: test pattern, then white
```

Quit DX Light first: both apps would fight over the strip.

## Supported hardware

Tested with the DX Light "PC SYNC Backlight" (device id `000603`, 63 LEDs,
firmware 1.8.2). Other strips on the same Robobloq platform (`1A86:FE07`)
should work; adjust the LED layout in the **Layout** tab and use the test
pattern to check it.

## Protocol

See [`docs/DXLight-reverse-engineering.md`](docs/DXLight-reverse-engineering.md).
In short: HID output reports of 64 bytes (report id 0), packets
`"SC" | len u16BE | seq | 0x80 | [start, R, G, B, end]… | sum mod 256`.

The protocol was re-implemented from observation for interoperability; no
vendor code is included in this repository.

## License

MIT
